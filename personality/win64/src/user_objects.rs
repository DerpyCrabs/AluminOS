//! Process-private, noninteractive window stations and their desktops.
//! A station selection changes the namespace used for CreateDesktop, never
//! the desktop carrying the caller's existing windows or input.
use crate::window::{INPUT_DESKTOP, WINDOW_STATION};
use alloc::{collections::BTreeMap, format, string::String, vec::Vec};

pub const STATION_ALL: u32 = 0x000f_037f;
pub const DESKTOP_ALL: u32 = 0x000f_01ff;
#[cfg(test)]
use crate::window::owner_acl;
use crate::{
    security::Token,
    window::{SESSION_SID, object_descriptor},
};
const READ_CONTROL: u32 = 0x20000;
const WRITE_DAC: u32 = 0x40000;
const WRITE_OWNER: u32 = 0x80000;
const CREATE_DESKTOP: u32 = 8;
pub const SESSION_STATION_ACCESS: u32 = READ_CONTROL | 0x307 | CREATE_DESKTOP;

fn expand_access(access: u32, desktop: bool) -> u32 {
    let (read, write, execute, all) = if desktop {
        (0x41, 0xbe, 0x100, DESKTOP_ALL)
    } else {
        (0x303, 0x1c, 0x60, STATION_ALL)
    };
    let mut mask = access & !0xf000_0000;
    for (flag, rights) in [
        (0x8000_0000, read),
        (0x4000_0000, write),
        (0x2000_0000, execute),
        (0x1000_0000, all),
    ] {
        if access & flag != 0 {
            mask |= READ_CONTROL | rights;
        }
    }
    mask
}

struct Object {
    pid: u32,
    name: String,
    station: Option<u64>,
    dacl: Vec<u8>,
}

struct Handle {
    pid: u32,
    object: u64,
    granted: u32,
}

pub struct UserObjects {
    next: u64,
    objects: BTreeMap<u64, Object>,
    handles: BTreeMap<u64, Handle>,
    selected: BTreeMap<u32, u64>,
}

impl UserObjects {
    pub const fn new() -> Self {
        Self {
            next: 0x5101_0000,
            objects: BTreeMap::new(),
            handles: BTreeMap::new(),
            selected: BTreeMap::new(),
        }
    }

    pub fn station(&self, pid: u32) -> u64 {
        self.selected.get(&pid).copied().unwrap_or(WINDOW_STATION)
    }

    fn handle(&self, pid: u32, h: u64) -> Result<&Handle, u32> {
        self.handles.get(&h).filter(|v| v.pid == pid).ok_or(6)
    }

    pub fn select(&mut self, pid: u32, h: u64) -> Result<(), u32> {
        if h == WINDOW_STATION {
            self.selected.remove(&pid);
        } else {
            if self.objects[&self.handle(pid, h)?.object].station.is_some() {
                return Err(6);
            }
            self.selected.insert(pid, h);
        }
        Ok(())
    }

    #[cfg(test)]
    fn create(
        &mut self,
        pid: u32,
        desktop: bool,
        name: Option<String>,
        exclusive: bool,
        access: u32,
        allowed: u32,
    ) -> Result<u64, u32> {
        self.create_with_acl(
            pid,
            desktop,
            name,
            exclusive,
            access,
            owner_acl(allowed),
            &Token::session(7),
        )
    }

    pub fn create_with_acl(
        &mut self,
        pid: u32,
        desktop: bool,
        name: Option<String>,
        exclusive: bool,
        access: u32,
        dacl: Vec<u8>,
        token: &Token,
    ) -> Result<u64, u32> {
        let parent = if !desktop {
            None
        } else if self.station(pid) == WINDOW_STATION {
            if name
                .as_ref()
                .is_some_and(|s| s.eq_ignore_ascii_case("Default"))
            {
                return Err(5);
            }
            Some(WINDOW_STATION)
        } else {
            let station = self.handle(pid, self.station(pid)).map_err(|_| 5u32)?;
            if station.granted & CREATE_DESKTOP == 0 {
                return Err(5);
            }
            Some(station.object)
        };
        let name = match name {
            Some(s) if !s.is_empty() && !s.contains('\\') && s.encode_utf16().count() < 256 => s,
            None if !desktop => format!("Service-{pid:x}-{:x}", self.next),
            _ => return Err(123),
        };
        if !desktop && name.eq_ignore_ascii_case("WinSta0") {
            return Err(5);
        }
        let existing = self.objects.iter().find(|(_, obj)| {
            obj.pid == pid && obj.station == parent && obj.name.eq_ignore_ascii_case(&name)
        });
        // Pipe handles start at 0x5110_0000.
        if self.next >= 0x5110_0000 {
            return Err(8);
        }
        let h = self.next;
        let (object, acl) = match existing {
            Some(_) if exclusive => return Err(183),
            Some((&id, obj)) => (id, &obj.dacl),
            None => (h, &dacl),
        };
        let all = if desktop { DESKTOP_ALL } else { STATION_ALL };
        let generic =
            [0x80000000, 0x40000000, 0x20000000, 0x10000000].map(|bit| expand_access(bit, desktop));
        let mut permitted = token.allowed(acl, generic)? & all;
        // Creation issues the creator's management handle once. Subsequent
        // opens always evaluate the full current DACL.
        if object == h && !token.restricted && token.member(&SESSION_SID) {
            permitted |= WRITE_DAC | WRITE_OWNER;
        }
        let mut granted = expand_access(access, desktop) & !0x0200_0000;
        if access & 0x0200_0000 != 0 {
            granted |= permitted;
        }
        if granted & !permitted != 0 || (desktop && granted & 2 == 0) {
            return Err(5);
        }
        self.next = h.checked_add(1).ok_or(8u32)?;
        if object == h {
            self.objects.insert(
                h,
                Object {
                    pid,
                    name,
                    station: parent,
                    dacl,
                },
            );
        }
        self.handles.insert(
            h,
            Handle {
                pid,
                object,
                granted,
            },
        );
        Ok(h)
    }

    pub fn info(&self, pid: u32, h: u64) -> Result<(bool, String), u32> {
        match h {
            WINDOW_STATION => Ok((false, "WinSta0".into())),
            INPUT_DESKTOP => Ok((true, "Default".into())),
            _ => {
                let obj = &self.objects[&self.handle(pid, h)?.object];
                Ok((obj.station.is_some(), obj.name.clone()))
            }
        }
    }

    pub fn descriptor(&self, pid: u32, h: u64, fields: u32) -> Result<Vec<u8>, u32> {
        if matches!(h, WINDOW_STATION | INPUT_DESKTOP) {
            return crate::window::user_object_descriptor(h, fields);
        }
        let handle = self.handle(pid, h)?;
        if handle.granted & READ_CONTROL == 0 {
            return Err(5);
        }
        object_descriptor(&self.objects[&handle.object].dacl, fields)
    }

    pub fn set_security(
        &mut self,
        pid: u32,
        h: u64,
        owner: Option<[u8; 12]>,
        dacl: Option<Vec<u8>>,
    ) -> Result<(), u32> {
        if matches!(h, WINDOW_STATION | INPUT_DESKTOP) {
            return Err(5);
        }
        let handle = self.handle(pid, h)?;
        if let Some(sid) = owner {
            if handle.granted & WRITE_OWNER == 0 {
                return Err(5);
            }
            // The local session has only one assignable owner.
            if sid != crate::window::SESSION_SID {
                return Err(1307);
            }
        }
        if let Some(acl) = dacl {
            if handle.granted & WRITE_DAC == 0 {
                return Err(5);
            }
            let object = handle.object;
            let acl = crate::security::merge_acl(Some(&acl), &[])?;
            self.objects.get_mut(&object).ok_or(6u32)?.dacl = acl;
        }
        Ok(())
    }

    pub fn close(&mut self, pid: u32, h: u64, desktop: bool) -> Result<(), u32> {
        if self.objects[&self.handle(pid, h)?.object].station.is_some() != desktop {
            return Err(6);
        }
        if h == self.station(pid) {
            return Err(170);
        }
        let mut current = self.handles.remove(&h).map(|h| h.object);
        while let Some(id) = current {
            if self.handles.values().any(|v| v.object == id)
                || self.objects.values().any(|v| v.station == Some(id))
            {
                break;
            }
            current = self.objects.remove(&id).and_then(|o| o.station);
        }
        Ok(())
    }

    pub fn retire(&mut self, pid: u32) {
        self.selected.remove(&pid);
        self.objects.retain(|_, o| o.pid != pid);
        self.handles.retain(|_, v| v.pid != pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_round_trips_denials_and_rechecks_each_open() {
        let mut objects = UserObjects::new();
        let restricted = crate::sid::well_known(18).unwrap();
        let dacl = crate::security::merge_acl(
            Some(&owner_acl(0x200c3)),
            &[
                (3, 0xd01be, 0, restricted.clone()),
                (1, 0x20003, 0, restricted.clone()),
            ],
        )
        .unwrap();
        let user = Token::session(7);
        let token = user
            .restrict(1, alloc::vec![], alloc::vec![restricted])
            .unwrap();
        let open = |objects: &mut UserObjects, access, token: &Token| {
            objects.create_with_acl(
                4,
                true,
                Some("D".into()),
                false,
                access,
                dacl.clone(),
                token,
            )
        };
        let h = open(&mut objects, 0xe0003, &user).unwrap();
        assert_eq!(&objects.descriptor(4, h, 0x17).unwrap()[44..], &dacl);
        assert_eq!(open(&mut objects, 2, &token), Err(5));
        assert!(open(&mut objects, 2, &user).is_ok());
        assert_eq!(
            objects.set_security(4, h, None, Some(alloc::vec![0;4])),
            Err(1336)
        );
        assert_eq!(&objects.descriptor(4, h, 4).unwrap()[44..], &dacl);
    }

    #[test]
    fn management_rights_are_handle_local_and_acl_updates_affect_reopens() {
        let mut objs = UserObjects::new();
        let create = |o: &mut UserObjects, access| {
            o.create(4, true, Some("desk".into()), false, access, 0x200c3)
        };
        let h = create(&mut objs, 0xe0003).unwrap();
        let alias = create(&mut objs, 0x20003).unwrap();
        assert_eq!(create(&mut objs, 0xe0003), Err(5));
        assert_eq!(
            objs.set_security(4, INPUT_DESKTOP, None, Some(owner_acl(0))),
            Err(5)
        );
        assert_eq!(
            objs.set_security(4, alias, None, Some(owner_acl(0))),
            Err(5)
        );
        assert_eq!(
            objs.set_security(4, h, Some([0; 12]), Some(owner_acl(0))),
            Err(1307)
        );
        objs.set_security(4, h, Some(crate::window::SESSION_SID), Some(owner_acl(1)))
            .unwrap();
        assert_eq!(
            &objs.descriptor(4, alias, 4).unwrap()[56..60],
            &1u32.to_le_bytes()
        );
        assert_eq!(create(&mut objs, 2), Err(5));
    }

    #[test]
    fn copied_station_descriptor_grants_creation_but_not_unrelated_write_access() {
        let mut objs = UserObjects::new();
        let sd = objs.descriptor(5, WINDOW_STATION, 4).unwrap();
        let mask = u32::from_le_bytes(sd[56..60].try_into().unwrap());
        for request in [0x8000_0008, 0xa] {
            let station = objs.create(5, false, None, false, request, mask).unwrap();
            objs.select(5, station).unwrap();
            assert!(
                objs.create(5, true, Some("isolated".into()), true, 2, DESKTOP_ALL)
                    .is_ok()
            );
        }
        assert_eq!(
            objs.create(5, false, None, false, 0x4000_0000, mask),
            Err(5)
        );
    }

    #[test]
    fn stations_scope_desktops_and_retain_parent_after_close() {
        let mut objs = UserObjects::new();
        let create = |o: &mut UserObjects, desktop, mask| {
            o.create(12, desktop, Some("Test".into()), true, mask, mask)
        };
        let original = create(&mut objs, true, DESKTOP_ALL).unwrap();
        let s = create(&mut objs, false, STATION_ALL).unwrap();
        assert_eq!(objs.select(13, s), Err(6));
        objs.select(12, s).unwrap();
        assert_eq!(objs.close(12, s, false), Err(170));
        let d = create(&mut objs, true, DESKTOP_ALL).unwrap();
        assert_ne!(original, d);
        assert_eq!(objs.select(12, d), Err(6));
        assert_eq!(objs.descriptor(13, d, 4), Err(6));
        assert_eq!(
            objs.descriptor(12, d, 4).unwrap()[56..60],
            DESKTOP_ALL.to_le_bytes()
        );
        objs.select(12, WINDOW_STATION).unwrap();
        objs.close(12, s, false).unwrap();
        assert_eq!(create(&mut objs, false, STATION_ALL), Err(183));
        objs.close(12, d, true).unwrap();
        let restricted = create(&mut objs, false, 1).unwrap();
        assert_eq!(objs.descriptor(12, restricted, 4), Err(5));
        assert_eq!(
            objs.create(
                12,
                false,
                Some("test".into()),
                false,
                STATION_ALL,
                STATION_ALL
            ),
            Err(5)
        );
        objs.select(12, restricted).unwrap();
        assert_eq!(create(&mut objs, true, DESKTOP_ALL), Err(5));
        objs.retire(12);
        assert_eq!(objs.station(12), WINDOW_STATION);
        assert_eq!(objs.info(12, restricted), Err(6));
    }
}
