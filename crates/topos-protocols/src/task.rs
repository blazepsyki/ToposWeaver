// SPDX-License-Identifier: MIT OR Apache-2.0

//! 연결 작업의 시작과 끝을 맞추는 부분입니다. 연결이 끝나면 stream도 끝나고, stream을 버리면 연결도 끝납니다.

use std::future::Future;
use std::time::Duration;

use futures::{FutureExt as _, StreamExt as _, stream};
use tokio::sync::{mpsc, watch};
use topos_core::connection::ConnectionEvent;

/// 접속부터 로그인까지 기다리는 시간입니다. 서버를 믿을지 묻는 동안은 세지 않습니다.
pub(crate) const CONNECT_LIMIT: Duration = Duration::from_secs(30);

/// 연결 작업이 이벤트를 보내는 곳입니다. 화면이 받지 못하면 기다리므로 메모리가 계속 늘지 않습니다.
pub(crate) type Events = mpsc::Sender<ConnectionEvent>;

/// `run`을 stream으로 바꿉니다. `run`이 끝나면 `Disconnected`나 `Error`를 한 번 보내고 stream을 끝냅니다.
/// `run`은 stream을 읽는 동안에만 진행되며, stream을 버리면 함께 사라집니다.
pub(crate) fn events<F>(run: impl FnOnce(Events) -> F) -> stream::BoxStream<'static, ConnectionEvent>
where
    F: Future<Output = Result<(), String>> + Send + 'static,
{
    let (tx, rx) = mpsc::channel(16);
    let state = (Some(run(tx).boxed()), None, rx);
    stream::unfold(state, |(mut work, mut last, mut rx)| async move {
        if let Some(running) = &mut work {
            let result = tokio::select! {
                biased;
                Some(event) = rx.recv() => return Some((event, (work, last, rx))),
                result = running => result,
            };
            work = None;
            last = Some(match result {
                Ok(()) => ConnectionEvent::Disconnected,
                Err(e) => ConnectionEvent::Error(e),
            });
            rx.close();
        }
        let event = rx.try_recv().ok().or_else(|| last.take())?;
        Some((event, (work, last, rx)))
    })
    .boxed()
}

/// 따로 실행하는 연결 작업을, 이벤트를 받는 쪽이 없어지면 멈춥니다.
pub(crate) async fn while_wanted(events: mpsc::UnboundedSender<ConnectionEvent>, work: impl Future<Output = ()>) {
    tokio::select! {
        _ = events.closed() => {}
        _ = work => {}
    }
}

/// `limit` 안에 끝나지 않으면 그만둡니다.
pub(crate) async fn within<T>(limit: Duration, work: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    let (_running, never) = watch::channel(false);
    within_unless(limit, never, work).await
}

/// [`within`]과 같지만 `paused`가 참인 동안은 시간을 세지 않고, 거짓이 되면 처음부터 다시 셉니다.
pub(crate) async fn within_unless<T, E: From<String>>(
    limit: Duration,
    mut paused: watch::Receiver<bool>,
    work: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    tokio::pin!(work);
    loop {
        let waiting = *paused.borrow_and_update();
        tokio::select! {
            biased;
            result = &mut work => return result,
            Ok(()) = paused.changed() => {}
            _ = tokio::time::sleep(limit), if !waiting => {
                return Err(format!("{}초 안에 서버가 응답하지 않아 접속을 그만두었습니다.", limit.as_secs()).into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[tokio::test]
    async fn events_end_once_after_the_work() {
        for (result, end) in [(Ok(()), "Disconnected"), (Err("이유".to_owned()), "Error(이유)")] {
            let stream = events(|events| async move {
                for n in 1..=3 {
                    let _ = events.send(ConnectionEvent::Data(vec![0; n])).await;
                }
                result
            });
            let seen: Vec<_> = stream.map(|e| format!("{e:?}")).collect().await;
            assert_eq!(seen, ["Data(1 bytes)", "Data(2 bytes)", "Data(3 bytes)", end]);
        }
    }

    #[tokio::test]
    async fn the_limit_does_not_run_while_asking() {
        const LIMIT: Duration = Duration::from_millis(150);
        let start = Instant::now();
        assert!(within(LIMIT, std::future::pending::<Result<(), String>>()).await.is_err());
        assert!(start.elapsed() < LIMIT * 6);

        let (asking, paused) = watch::channel(false);
        let answered = async {
            asking.send_replace(true);
            tokio::time::sleep(LIMIT * 3).await;
            asking.send_replace(false);
            Ok::<_, String>(1)
        };
        assert_eq!(within_unless(LIMIT, paused, answered).await, Ok(1));

        let (asking, paused) = watch::channel(true);
        let silent = async {
            asking.send_replace(false);
            std::future::pending::<Result<(), String>>().await
        };
        assert!(within_unless(LIMIT, paused, silent).await.is_err());
    }
}
