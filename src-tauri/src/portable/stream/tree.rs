use super::super::PortableEntry;
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use tidy_catalog::{id, intake::portable::Entry};

pub(super) trait Tree {
    fn children(&mut self, parent: Option<&str>) -> Result<Vec<PortableEntry>>;
}
#[derive(Clone, Serialize)]
pub(super) struct Choice {
    token: String,
    name: String,
    folder: bool,
    path: String,
}
#[derive(Clone)]
struct Node {
    handle: String,
    parent: Option<String>,
    choice: Choice,
}
#[derive(Default)]
pub(super) struct Grant {
    session: String,
    nodes: HashMap<String, Node>,
    // A repeated visit within one tree returns the same opaque row tokens.
    pages: HashMap<Option<String>, Vec<Choice>>,
}
#[derive(Default)]
pub(super) struct Scan {
    pub device: String,
    pub entries: Vec<Entry>,
    pub handles: Vec<String>,
}

fn valid(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['/', '\\', '\0'])
}
fn children(tree: &mut dyn Tree, parent: Option<&str>) -> Result<Vec<PortableEntry>> {
    let nodes = tree.children(parent)?;
    ensure!(
        nodes
            .iter()
            .all(|n| !n.is_filesystem && !n.id.is_empty() && valid(&n.name)),
        "无法核对便携设备原名或来源"
    );
    Ok(nodes)
}

impl Grant {
    pub fn browse(
        &mut self,
        tree: &mut dyn Tree,
        session: &str,
        parent: Option<&str>,
    ) -> Result<Vec<Choice>> {
        if parent.is_none() {
            *self = Self {
                session: session.to_owned(),
                ..Self::default()
            };
        }
        ensure!(self.session == session, "图库已变化，请刷新设备");
        let key = parent.map(str::to_owned);
        if let Some(rows) = self.pages.get(&key) {
            return Ok(rows.clone());
        }
        let root = parent
            .map(|p| {
                self.nodes
                    .get(p)
                    .filter(|n| n.choice.folder)
                    .cloned()
                    .context("设备授权已失效，请刷新")
            })
            .transpose()?;
        let page = children(tree, root.as_ref().map(|r| r.handle.as_str()))?;
        let mut rows = Vec::new();
        for item in page {
            let path = match &root {
                Some(root) => format!("{}/{}", root.choice.path, item.name),
                None => item.name.clone(),
            };
            ensure!(path.matches('/').count() < 128, "设备目录层级异常");
            let choice = Choice {
                token: id(),
                name: item.name,
                folder: item.is_folder,
                path,
            };
            self.nodes.insert(
                choice.token.clone(),
                Node {
                    handle: item.id,
                    parent: key.clone(),
                    choice: choice.clone(),
                },
            );
            rows.push(choice);
        }
        self.pages.insert(key, rows.clone());
        Ok(rows)
    }

    pub fn scan(
        &mut self,
        tree: &mut dyn Tree,
        session: &str,
        selection: &[String],
        cancelled: &impl Fn() -> bool,
    ) -> Result<Scan> {
        ensure!(
            session == self.session && !selection.is_empty(),
            "请重新授权设备来源"
        );
        let mut roots = HashSet::new();
        let mut ancestors = HashSet::new();
        let mut selected = HashSet::new();
        let tokens: HashSet<_> = selection.iter().collect();
        let mut expected = HashMap::new();
        for token in selection {
            let mut node = self.nodes.get(token).context("所选设备已失效，请刷新")?;
            ensure!(node.parent.is_some(), "请选择设备下的目录或文件");
            let leaf = node;
            let mut covered = false;
            while let Some(parent) = &node.parent {
                covered |= tokens.contains(parent);
                node = self.nodes.get(parent).context("无法核对设备目录")?;
            }
            if covered {
                continue;
            }
            selected.insert(leaf.handle.clone());
            node = leaf;
            expected.insert(node.handle.as_str(), node);
            while let Some(parent) = &node.parent {
                node = self.nodes.get(parent).context("无法核对设备目录")?;
                expected.insert(node.handle.as_str(), node);
                ancestors.insert(node.handle.clone());
            }
            roots.insert(node.handle.clone());
        }
        ensure!(roots.len() == 1, "请一次选择一台设备");
        // Re-enumerate actual parents and use only PIDLs witnessed in this
        // walk. Never construct a copy request from the old browsing handle.
        let mut scan = Scan::default();
        let mut seen = HashSet::new();
        let mut stack = Vec::new();
        for device in children(tree, None)? {
            if roots.contains(&device.id) {
                ensure!(
                    device.is_folder
                        && expected
                            .get(device.id.as_str())
                            .is_some_and(|n| n.choice.name == device.name
                                && n.choice.folder == device.is_folder
                                && n.parent.is_none()),
                    "设备已变化，请重新选择"
                );
                scan.device = device.name;
                stack.push((device.id, String::new(), false));
            }
        }
        ensure!(stack.len() == 1, "设备连接已变化，请重新选择");
        while let Some((handle, path, covered)) = stack.pop() {
            ensure!(!cancelled(), "已取消设备枚举");
            ensure!(path.matches('/').count() < 128, "设备目录层级异常");
            // Explicit overlapping selections are merged before traversal.
            // Repeating a physical handle during enumeration is ambiguous:
            // it can be a device cycle or a second item silently omitted.
            ensure!(
                seen.insert(handle.clone()),
                "设备条目标识重复或目录循环，请重新枚举"
            );
            let include = covered || selected.contains(&handle);
            // A directory error is a recorded gap, never an empty successful
            // folder. Traversal continues for the other selected directories.
            let Ok(nodes) = children(tree, Some(&handle)) else {
                if !include || path.is_empty() {
                    anyhow::bail!("无法读取设备存储，请检查授权后重新连接")
                }
                scan.entries.push(Entry { path, gap: true });
                scan.handles.push(String::new());
                continue;
            };
            for child in nodes {
                ensure!(!cancelled(), "已取消设备枚举");
                let take = include || selected.contains(&child.id);
                if !take && !ancestors.contains(&child.id) {
                    continue;
                }
                if !include {
                    ensure!(
                        expected
                            .get(child.id.as_str())
                            .is_some_and(|n| n.choice.name == child.name
                                && n.choice.folder == child.is_folder
                                && n.parent
                                    .as_ref()
                                    .and_then(|p| self.nodes.get(p))
                                    .is_some_and(|p| p.handle == handle)),
                        "所选项目已变化，请重新枚举"
                    );
                }
                let next = if path.is_empty() {
                    child.name
                } else {
                    format!("{path}/{}", child.name)
                };
                if child.is_folder {
                    stack.push((child.id, next, take));
                } else if take {
                    ensure!(
                        seen.insert(child.id.clone()),
                        "设备条目标识重复，请重新枚举"
                    );
                    scan.entries.push(Entry {
                        path: next,
                        gap: false,
                    });
                    scan.handles.push(child.id);
                }
            }
        }
        ensure!(selected.is_subset(&seen), "设备所选项目不完整，请重新枚举");
        ensure!(!scan.entries.is_empty(), "所选目录没有可接收的项目");
        Ok(scan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn node(key: &str, name: &str, folder: bool) -> PortableEntry {
        PortableEntry {
            id: key.to_owned(),
            name: name.to_owned(),
            is_folder: folder,
            is_filesystem: false,
        }
    }
    #[derive(Default)]
    struct Device {
        changed: bool,
        missing: bool,
        locked: bool,
        local: bool,
        duplicate: bool,
        cycle: bool,
    }
    impl Tree for Device {
        fn children(&mut self, parent: Option<&str>) -> Result<Vec<PortableEntry>> {
            Ok(match parent {
                None => vec![node(
                    "D",
                    if self.changed { "different" } else { "phone" },
                    true,
                )],
                Some("D") => vec![node("A", "DCIM", true), node("B", "Album", true)],
                Some("A") => vec![node(if self.missing { "new" } else { "1" }, "a.jpg", false)],
                Some("B") if self.cycle => vec![node("B", "cycle", true)],
                Some("B") if self.duplicate => vec![node("1", "another.jpg", false)],
                Some("B") if !self.locked => {
                    let mut child = node("2", "a.jpg", false);
                    child.is_filesystem = self.local;
                    vec![child]
                }
                _ => anyhow::bail!("locked"),
            })
        }
    }
    #[test]
    fn one_grant_merges_ancestors_keeps_directory_aliases_and_records_gaps() -> Result<()> {
        let mut dev = Device::default();
        let mut grant = Grant::default();
        let root = grant.browse(&mut dev, "s", None)?[0].token.clone();
        let dirs = grant.browse(&mut dev, "s", Some(&root))?;
        let leaf = grant.browse(&mut dev, "s", Some(&dirs[0].token))?[0]
            .token
            .clone();
        let paths = vec![
            leaf.clone(),
            dirs[0].token.clone(),
            dirs[1].token.clone(),
            leaf,
        ];
        let scan = grant.scan(&mut dev, "s", &paths, &|| false)?;
        let names: HashSet<_> = scan.entries.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(names, HashSet::from(["DCIM/a.jpg", "Album/a.jpg"]));
        assert_eq!(scan.entries.len(), 2);
        assert_eq!(scan.handles.len(), 2);
        dev.locked = true;
        let scan = grant.scan(&mut dev, "s", &paths, &|| false)?;
        assert!(scan.entries.iter().any(|e| e.gap && e.path == "Album"));
        assert!(grant.scan(&mut dev, "s", &paths, &|| true).is_err());
        dev.locked = false;
        dev.local = true;
        let scan = grant.scan(&mut dev, "s", &paths, &|| false)?;
        assert!(scan.entries.iter().any(|e| e.gap && e.path == "Album"));
        Ok(())
    }
    #[test]
    fn device_cycles_and_duplicate_handles_cannot_silently_drop_items() -> Result<()> {
        let mut dev = Device::default();
        let mut grant = Grant::default();
        let root = grant.browse(&mut dev, "s", None)?[0].token.clone();
        let dirs = grant.browse(&mut dev, "s", Some(&root))?;
        let selection = [dirs[0].token.clone(), dirs[1].token.clone()];
        dev.cycle = true;
        assert!(grant.scan(&mut dev, "s", &selection, &|| false).is_err());
        dev.cycle = false;
        dev.duplicate = true;
        assert!(grant.scan(&mut dev, "s", &selection, &|| false).is_err());
        Ok(())
    }
    #[test]
    fn old_grants_changed_name_missing_item_and_device_root_are_refused() -> Result<()> {
        let mut dev = Device::default();
        let mut grant = Grant::default();
        let root = grant.browse(&mut dev, "s", None)?[0].token.clone();
        let dirs = grant.browse(&mut dev, "s", Some(&root))?;
        let leaf = grant.browse(&mut dev, "s", Some(&dirs[0].token))?[0]
            .token
            .clone();
        assert!(grant.scan(&mut dev, "s", &[root], &|| false).is_err());
        let choice = [leaf];
        assert!(grant
            .scan(&mut dev, "different", &choice, &|| false)
            .is_err());
        dev.changed = true;
        assert!(grant.scan(&mut dev, "s", &choice, &|| false).is_err());
        dev.changed = false;
        dev.missing = true;
        assert!(grant.scan(&mut dev, "s", &choice, &|| false).is_err());
        dev.missing = false;
        grant.browse(&mut dev, "s", None)?;
        assert!(grant.scan(&mut dev, "s", &choice, &|| false).is_err());
        Ok(())
    }
}
