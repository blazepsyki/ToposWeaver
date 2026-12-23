// SPDX-License-Identifier: MIT OR Apache-2.0

use std::sync::Arc;
use std::time::Duration;
use russh::{client, ChannelMsg};
use russh::keys::PublicKeyOrCertificate;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use crate::connection::{ConnectionEvent, ConnectionInput};
use iced::futures::{self, StreamExt};

pub struct ClientHandler;

impl client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        _server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

enum SshState {
    Init { host: String, port: u16, user: String, pass: String, keepalive: u64, terminal_type: String },
    Connecting(client::Handle<ClientHandler>, String),
    Connected {
        session: client::Handle<ClientHandler>,
        output: russh::ChannelReadHalf,
        writer: JoinHandle<Result<(), String>>,
    },
    Finished,
}

pub fn connect_and_subscribe(
    host: String,
    port: u16,
    user: String,
    password: String,
    keepalive: u64,
    terminal_type: String,
) -> futures::stream::BoxStream<'static, ConnectionEvent> {
    let initial_state = SshState::Init { host, port, user, pass: password, keepalive, terminal_type };

    futures::stream::unfold(initial_state, |state| async move {
        match state {
            SshState::Init { host, port, user, pass, keepalive, terminal_type } => {
                let mut config = client::Config::default();
                if keepalive > 0 {
                    config.keepalive_interval = Some(Duration::from_secs(keepalive));
                }
                let config = Arc::new(config);

                let mut session = match client::connect(config, (host.as_str(), port), ClientHandler).await {
                    Ok(s) => s,
                    Err(e) => return Some((ConnectionEvent::Error(e.to_string()), SshState::Finished)),
                };

                match session.authenticate_password(user, pass).await {
                    Ok(russh::client::AuthResult::Success) => {
                        Some((ConnectionEvent::Data(b"Authenticated...\n".to_vec()), SshState::Connecting(session, terminal_type)))
                    },
                    Ok(_) => Some((ConnectionEvent::Error("Auth failed".into()), SshState::Finished)),
                    Err(e) => Some((ConnectionEvent::Error(e.to_string()), SshState::Finished)),
                }
            }
            SshState::Connecting(session, terminal_type) => {
                let channel = match session.channel_open_session().await {
                    Ok(c) => c,
                    Err(e) => return Some((ConnectionEvent::Error(e.to_string()), SshState::Finished)),
                };

                if let Err(e) = channel.request_pty(true, &terminal_type, 80, 24, 0, 0, &[]).await {
                    return Some((ConnectionEvent::Error(e.to_string()), SshState::Finished));
                }

                if let Err(e) = channel.request_shell(true).await {
                    return Some((ConnectionEvent::Error(e.to_string()), SshState::Finished));
                }

                let (iced_to_ssh_tx, iced_to_ssh_rx) = mpsc::unbounded_channel::<ConnectionInput>();
                let (output, input) = channel.split();
                let writer = tokio::spawn(write_input(input, iced_to_ssh_rx));
                Some((ConnectionEvent::Connected(iced_to_ssh_tx), SshState::Connected { session, output, writer }))
            }
            SshState::Connected { session, mut output, mut writer } => {
                tokio::select! {
                    // Output must be read from the channel: russh stops the whole session
                    // once the channel's bounded buffer fills up.
                    msg = output.wait() => {
                        let data = match msg {
                            Some(ChannelMsg::Data { data }) => data.to_vec(),
                            Some(ChannelMsg::Close) => b"\r\nConnection closed by foreign host.\r\n".to_vec(),
                            Some(_) => vec![],
                            None => return Some((ConnectionEvent::Disconnected, SshState::Finished)),
                        };
                        Some((ConnectionEvent::Data(data), SshState::Connected { session, output, writer }))
                    }
                    res = &mut writer => {
                        let event = match res {
                            Ok(Ok(())) => ConnectionEvent::Disconnected,
                            Ok(Err(e)) => ConnectionEvent::Error(e),
                            Err(e) => ConnectionEvent::Error(e.to_string()),
                        };
                        Some((event, SshState::Finished))
                    }
                }
            }
            SshState::Finished => None,
        }
    }).boxed()
}

/// Sends input until the session is shut down. It runs as a separate task because a large paste
/// waits for the server's window, which only opens while output keeps being read.
async fn write_input(
    channel: russh::ChannelWriteHalf<client::Msg>,
    mut input: mpsc::UnboundedReceiver<ConnectionInput>,
) -> Result<(), String> {
    while let Some(input) = input.recv().await {
        match input {
            ConnectionInput::Data(data) => {
                channel.data(&data[..]).await.map_err(|e| format!("Send Error: {}", e))?;
            }
            ConnectionInput::Resize { cols, rows } => {
                channel
                    .window_change(cols as u32, rows as u32, 0, 0)
                    .await
                    .map_err(|e| format!("Resize Error: {}", e))?;
            }
            ConnectionInput::Shutdown => break,
            ConnectionInput::RemoteInput(_)
            | ConnectionInput::SyncKeyboardIndicators(_)
            | ConnectionInput::ReleaseAllModifiers => {}
        }
    }
    Ok(())
}
