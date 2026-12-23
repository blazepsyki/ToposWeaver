// SPDX-License-Identifier: MIT OR Apache-2.0

//! Linux 서버의 CPU, 메모리, 디스크, 네트워크 사용량을 SSH로 읽습니다. 서버에 설치할 것은 없습니다.

use crate::ssh::Client;

/// 로그인 셸의 종류에 상관없이 같은 결과가 나오도록 `sh`로 실행합니다. 응답이 없는 네트워크 폴더에서
/// 멈추지 않도록 디스크는 로컬만 읽습니다.
const COMMAND: &str = "sh -c 'LC_ALL=C; export LC_ALL; \
    echo @stat; head -n 1 /proc/stat; echo @cores; grep -c ^processor /proc/cpuinfo; \
    echo @mem; cat /proc/meminfo; echo @load; cat /proc/loadavg; echo @uptime; cat /proc/uptime; \
    echo @net; cat /proc/net/dev; echo @disk; df -kPl || df -kP' 2>/dev/null";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Disk {
    pub mount: String,
    pub total: u64,
    pub used: u64,
}

/// 한 시점의 값입니다. 크기는 모두 바이트입니다.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sample {
    cpu_total: u64,
    cpu_idle: u64,
    pub cores: u32,
    pub mem_total: u64,
    pub mem_used: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub load: [f32; 3],
    /// 서버를 켠 뒤 지난 초입니다.
    pub uptime: u64,
    /// 켠 뒤로 받은 양과 보낸 양이며, 자기 자신과의 통신은 뺍니다.
    pub received: u64,
    pub sent: u64,
    pub disks: Vec<Disk>,
}

impl Sample {
    /// 앞서 읽은 값과 비교한 CPU 사용률(0~1)입니다.
    pub fn cpu_since(&self, before: &Self) -> Option<f32> {
        let total = self.cpu_total.checked_sub(before.cpu_total).filter(|t| *t > 0)?;
        let idle = self.cpu_idle.saturating_sub(before.cpu_idle).min(total);
        Some((total - idle) as f32 / total as f32)
    }
}

/// `None`이면 Linux가 아니어서 읽을 수 없는 서버입니다.
pub async fn read(client: &Client) -> Result<Option<Sample>, String> {
    client.exec(COMMAND).await.map(|output| parse(&output))
}

fn parse(output: &str) -> Option<Sample> {
    let section = |name: &'static str| {
        output.lines().skip_while(move |l| l.trim() != name).skip(1).take_while(|l| !l.starts_with('@'))
    };
    let number = |text: &str| text.parse::<u64>().ok();

    let cpu: Vec<u64> = section("@stat").next()?.strip_prefix("cpu ")?.split_whitespace().filter_map(number).collect();
    let mem = |name: &str| {
        let line = section("@mem").find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))?;
        Some(number(line.split_whitespace().next()?)? * 1024)
    };
    let mem_total = mem("MemTotal")?;
    // 오래된 커널에는 MemAvailable이 없습니다.
    let available = mem("MemAvailable").or_else(|| Some(mem("MemFree")? + mem("Buffers")? + mem("Cached")?))?;
    let swap_total = mem("SwapTotal").unwrap_or(0);

    let mut load = [0.; 3];
    let averages = section("@load").next().unwrap_or_default().split_whitespace();
    for (slot, value) in load.iter_mut().zip(averages) {
        *slot = value.parse().unwrap_or(0.);
    }
    let (mut received, mut sent) = (0, 0);
    for line in section("@net") {
        let Some((name, values)) = line.split_once(':') else { continue };
        let values: Vec<u64> = values.split_whitespace().filter_map(number).collect();
        if name.trim() != "lo" && values.len() > 8 {
            received += values[0];
            sent += values[8];
        }
    }
    Some(Sample {
        // 앞의 여덟 값만 더합니다. 뒤의 guest 시간은 user에 이미 들어 있습니다.
        cpu_total: cpu.iter().take(8).sum(),
        cpu_idle: cpu.get(3)? + cpu.get(4).unwrap_or(&0),
        cores: section("@cores").next().and_then(|l| l.trim().parse().ok()).unwrap_or(1),
        mem_total,
        mem_used: mem_total.saturating_sub(available),
        swap_total,
        swap_used: swap_total.saturating_sub(mem("SwapFree").unwrap_or(0)),
        load,
        uptime: section("@uptime").next()?.split('.').next()?.trim().parse().ok()?,
        received,
        sent,
        disks: disks(section("@disk")),
    })
}

/// 실제 저장 장치만 남기고, 같은 장치가 여러 곳에 있으면 처음 것만 남깁니다.
fn disks<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<Disk> {
    let mut seen = Vec::new();
    let mut disks = Vec::new();
    for line in lines.skip(1) {
        let mut fields = line.split_whitespace();
        let (Some(device), Some(total), Some(used)) = (fields.next(), fields.next(), fields.next()) else { continue };
        let mount = fields.skip(2).collect::<Vec<_>>().join(" ");
        let real = device.starts_with("/dev/") && !device.starts_with("/dev/loop") || mount == "/";
        let (Ok(total), Ok(used)) = (total.parse::<u64>(), used.parse::<u64>()) else { continue };
        if real && total > 0 && !seen.contains(&device) {
            seen.push(device);
            disks.push(Disk { mount, total: total * 1024, used: used * 1024 });
        }
    }
    disks
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: &str = "\
@stat
cpu  100 0 50 800 50 0 0 0 0 0
@cores
4
@mem
MemTotal:       1000 kB
MemFree:         100 kB
MemAvailable:    400 kB
SwapTotal:       200 kB
SwapFree:        150 kB
@load
0.50 0.25 0.10 1/200 1234
@uptime
3661.52 100.00
@net
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 999 1 0 0 0 0 0 0 999 1 0 0 0 0 0 0
  eth0: 1000 1 0 0 0 0 0 0 2000 1 0 0 0 0 0 0
wlan0:10 1 0 0 0 0 0 0 20 1 0 0 0 0 0 0
@disk
Filesystem     1024-blocks    Used Available Capacity Mounted on
/dev/sda1           100000   40000     60000      40% /
tmpfs                 1000       0      1000       0% /run
/dev/loop1             100     100         0     100% /snap/x
/dev/sda1           100000   40000     60000      40% /again
/dev/sdb1           200000   50000    150000      25% /mnt/my share
";

    #[test]
    fn reads_linux_values() {
        let s = parse(OUTPUT).unwrap();
        assert_eq!((s.cores, s.uptime, s.load), (4, 3661, [0.5, 0.25, 0.1]));
        assert_eq!((s.mem_total, s.mem_used), (1000 * 1024, 600 * 1024));
        assert_eq!((s.swap_total, s.swap_used), (200 * 1024, 50 * 1024));
        assert_eq!((s.received, s.sent), (1010, 2020));
        let mounts: Vec<_> = s.disks.iter().map(|d| (d.mount.as_str(), d.used / 1024)).collect();
        assert_eq!(mounts, [("/", 40000), ("/mnt/my share", 50000)]);
    }

    #[test]
    fn cpu_usage_needs_two_samples() {
        let before = parse(OUTPUT).unwrap();
        let after = parse(&OUTPUT.replace("cpu  100 0 50 800 50", "cpu  130 0 60 850 60")).unwrap();
        assert_eq!(after.cpu_since(&before), Some(0.4));
        assert_eq!(before.cpu_since(&before), None);
        assert_eq!(before.cpu_since(&after), None);
    }

    #[test]
    fn other_systems_are_not_supported() {
        assert_eq!(parse(""), None);
        assert_eq!(parse("@stat\n@cores\n@mem\n@load\n@uptime\n@net\n@disk\n"), None);
    }
}
