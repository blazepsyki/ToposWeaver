// SPDX-License-Identifier: MIT OR Apache-2.0

//! 탭과 분할 배치입니다. 세션은 저장한 번호로 가리키므로 비밀번호나 연결 설정은 들어 있지 않습니다.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::files;
use crate::profile::Target;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tab {
    /// 저장한 세션의 번호입니다.
    Session(u64),
    /// 저장하지 않은 주소나 이 PC의 셸입니다.
    Address { name: String, target: Target },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    /// 나눈 방향의 크기입니다. 다시 열 때 창 크기가 다르면 비율대로 바뀝니다.
    pub size: f32,
    pub pane: Pane,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pane {
    Tabs {
        tabs: Vec<Tab>,
        /// 앞에 보이는 탭의 순서입니다.
        active: usize,
    },
    Split {
        /// 위아래로 나눴는지입니다.
        down: bool,
        parts: Vec<Part>,
    },
}

impl Pane {
    /// 나눈 것이 하나뿐이면 나누지 않습니다.
    pub fn split(down: bool, mut parts: Vec<Part>) -> Option<Self> {
        match parts.len() {
            0 | 1 => parts.pop().map(|part| part.pane),
            _ => Some(Self::Split { down, parts }),
        }
    }

    fn collect<'a>(&'a self, out: &mut Vec<&'a Tab>) {
        match self {
            Self::Tabs { tabs, .. } => out.extend(tabs),
            Self::Split { parts, .. } => parts.iter().for_each(|part| part.pane.collect(out)),
        }
    }
}

/// 화면에서 창이 있는 자리입니다.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Detached {
    pub tab: Tab,
    pub area: Area,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub name: String,
    pub pane: Option<Pane>,
    /// 별도 창에 있는 세션입니다.
    pub detached: Vec<Detached>,
}

impl Layout {
    pub fn tabs(&self) -> Vec<&Tab> {
        let mut tabs = Vec::new();
        self.pane.iter().for_each(|pane| pane.collect(&mut tabs));
        tabs.extend(self.detached.iter().map(|d| &d.tab));
        tabs
    }

    pub fn is_empty(&self) -> bool {
        self.pane.is_none() && self.detached.is_empty()
    }
}

/// 파일에 저장하는 배치입니다.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layouts {
    /// 주 창의 자리입니다.
    pub window: Option<Area>,
    /// 마지막으로 쓴 배치입니다.
    pub last: Layout,
    pub saved: Vec<Layout>,
}

pub struct LayoutStore {
    path: PathBuf,
    data: Layouts,
}

impl LayoutStore {
    pub fn default_path() -> PathBuf {
        files::data_dir().join("topos_weaver_layouts.json")
    }

    /// 읽지 못했으면 사용자에게 알릴 글도 반환합니다.
    pub fn load(path: PathBuf) -> (Self, Option<String>) {
        let (data, notice) = files::load_config(&path);
        (Self { path, data }, notice)
    }

    pub fn data(&self) -> &Layouts {
        &self.data
    }

    /// 지금의 창과 배치를 기억합니다. `last`가 없으면 전에 기억한 배치를 그대로 둡니다. 저장하지 못해도 같은 값을
    /// 다시 저장하지는 않습니다.
    pub fn remember(&mut self, window: Area, last: Option<Layout>) -> Result<(), String> {
        self.data.window = Some(window);
        self.data.last = last.unwrap_or_else(|| self.data.last.clone());
        files::save_config(&self.path, &self.data)
    }

    fn commit(&mut self, saved: Vec<Layout>) -> Result<(), String> {
        let data = Layouts { saved, ..self.data.clone() };
        files::save_config(&self.path, &data)?;
        self.data = data;
        Ok(())
    }

    pub fn named(&self, name: &str) -> Option<&Layout> {
        self.data.saved.iter().find(|layout| layout.name == name)
    }

    /// 배치를 저장합니다. 이름이 같은 것이 있으면 바꿉니다.
    pub fn save(&mut self, layout: Layout) -> Result<(), String> {
        let mut saved = self.data.saved.clone();
        match saved.iter_mut().find(|l| l.name == layout.name) {
            Some(old) => *old = layout,
            None => saved.push(layout),
        }
        self.commit(saved)
    }

    pub fn rename(&mut self, name: &str, new: String) -> Result<(), String> {
        let mut saved = self.data.saved.clone();
        saved.iter_mut().filter(|l| l.name == name).for_each(|l| l.name = new.clone());
        self.commit(saved)
    }

    pub fn delete(&mut self, name: &str) -> Result<(), String> {
        self.commit(self.data.saved.iter().filter(|l| l.name != name).cloned().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs(ids: &[u64]) -> Pane {
        Pane::Tabs { tabs: ids.iter().map(|id| Tab::Session(*id)).collect(), active: 0 }
    }

    #[test]
    fn layouts_survive_a_restart() {
        let path = std::env::temp_dir().join(format!("topos_layouts_{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let shell = Tab::Address { name: "셸".into(), target: Target::Local { program: "cmd.exe".into(), args: vec![] } };
        let area = Area { x: -1200., y: 10., width: 800., height: 600., maximized: false };
        let part = |pane, size| Part { size, pane };
        let inner = Pane::split(true, vec![part(tabs(&[2]), 200.), part(tabs(&[3, 4]), 300.)]).unwrap();
        let layout = Layout {
            name: "운영".into(),
            pane: Pane::split(false, vec![part(tabs(&[1]), 400.), part(inner, 500.)]),
            detached: vec![Detached { tab: shell.clone(), area }],
        };
        let (mut store, notice) = LayoutStore::load(path.clone());
        assert!(notice.is_none() && store.data().last.is_empty());
        store.save(layout.clone()).unwrap();
        store.save(Layout { name: "둘째".into(), ..layout.clone() }).unwrap();
        store.remember(area, Some(layout.clone())).unwrap();
        // 세션을 열지 않고 끝내면 전에 기억한 배치가 남습니다.
        store.remember(Area { maximized: true, ..area }, None).unwrap();

        let (mut store, _) = LayoutStore::load(path.clone());
        assert_eq!((store.data().window.unwrap().maximized, &store.data().last), (true, &layout));
        let ids: Vec<_> = store.named("운영").unwrap().tabs().into_iter().cloned().collect();
        assert_eq!(ids, [Tab::Session(1), Tab::Session(2), Tab::Session(3), Tab::Session(4), shell]);
        store.save(Layout { name: "운영".into(), ..Layout::default() }).unwrap();
        store.rename("둘째", "셋째".into()).unwrap();
        store.delete("운영").unwrap();
        let names: Vec<_> = store.data().saved.iter().map(|l| l.name.clone()).collect();
        assert_eq!(names, ["셋째"]);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_split_with_one_part_is_not_a_split() {
        assert_eq!(Pane::split(true, vec![]), None);
        assert_eq!(Pane::split(true, vec![Part { size: 1., pane: tabs(&[1]) }]), Some(tabs(&[1])));
    }
}
