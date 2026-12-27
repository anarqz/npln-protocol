// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 anarqz and contributors. Part of npln-protocol: https://github.com/anarqz/npln-protocol
// Free software under the GNU AGPL v3 or later (LICENSE), with the terms in ADDITIONAL-TERMS.md.
//! Messages of `nn.npln.toyohr.v1` (contracts/), the services one game has of its own.
//!
//! The Core itself runs the players' messages ([`RECV_MESSAGE`]). The rest is the game's rules' to answer
//! ([`crate::GameRules::call`]): what is played when, a player's save. Nothing here says which stages, rules or saves:
//! that is the game's.

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::Hasher;

use crate::value::{Fields, MAX_DEPTH};
use crate::wire::{self, Msg, Result, WireError};

/// A player's messages: kept open like [`crate::msgs`]'s inbox, with a cursor in every message.
pub const RECV_MESSAGE: &str = "/nn.npln.toyohr.v1.LobbyMessaging/RecvMessage";
pub const SEND_MESSAGE: &str = "/nn.npln.toyohr.v1.LobbyMessaging/SendMessage";
pub const SEND_LOBBY_MESSAGE: &str = "/nn.npln.toyohr.v1.LobbyMessaging/SendLobbyMessage";
pub const VS_PARAMS: &str = "/nn.npln.toyohr.v1.Schedule/SelectVsParams";
pub const VS_SCHEDULES: &str = "/nn.npln.toyohr.v1.Schedule/SelectVsSchedules";
pub const COOP_SCHEDULES: &str = "/nn.npln.toyohr.v1.Schedule/SelectCoopSchedules";
pub const SEASON_SCHEDULES: &str = "/nn.npln.toyohr.v1.Schedule/SelectSeasonSchedules";
pub const LEAGUE_SCHEDULES: &str = "/nn.npln.toyohr.v1.Schedule/SelectLeagueSchedules";
pub const GET_SAVE: &str = "/nn.npln.toyohr.v1.CloudSave/GetSaveRecord";
pub const CREATE_SAVE: &str = "/nn.npln.toyohr.v1.CloudSave/CreateSaveRecord";
pub const WRITE_SAVE: &str = "/nn.npln.toyohr.v1.CloudSave/WriteSaveRecord";
pub const CHANGE_USER_NAME: &str = "/nn.npln.toyohr.v1.CloudSave/ChangeUserName";
pub const GET_VIOLATION: &str = "/nn.npln.toyohr.v1.UserScreening/GetViolation";
pub const LOCKER_DOCUMENTS: &str = "/nn.npln.toyohr.v1.Locker/SelectDocuments";
pub const CANOLA_DOCUMENTS: &str = "/nn.npln.toyohr.v1.Canola/SelectDocuments";
pub const FEST_SCHEDULE: &str = "/nn.npln.toyohr.v1.FestService/SelectFestSchedule";
pub const INITIALIZE_ATTRIBUTES: &str = "/nn.npln.toyohr.v1.GameRecord/InitializeAttributes";
pub const CREATE_FEST_POWER: &str = "/nn.npln.toyohr.v1.GameRecord/CreateFestPowerMeasurement";
pub const GET_DOCUMENT: &str = "/nn.npln.ugcstore.v1.Ugcstore/GetDocument";
pub const RUN_QUERY: &str = "/nn.npln.ugcstore.v1.Ugcstore/RunQuery";

// ---- messages between players ----------------------------------------------------------------

/// How long the game waits for a message before it takes the stream for lost.
const IDLE_SECS: u64 = 60;

/// Where a stream of messages stands. The game drops a message whose cursor is not after the last one it saw, so
/// each is after every one before it, whatever the clock does.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cursor {
    ms: u64,
    n: u32,
}

impl Cursor {
    pub fn next(&mut self, now: f64) -> String {
        let ms = (now * 1000.0) as u64;
        if ms > self.ms {
            *self = Self { ms, n: 0 };
        } else {
            self.n += 1;
        }
        format!(r#"{{"v":1,"t":"{}-{}"}}"#, self.ms, self.n)
    }
}

/// `RecvMessageResponse {2 KeepAlive {1 idle timeout, 2 cursor}}`: opens the stream, and keeps it.
pub fn keep_alive(cursor: &str) -> Vec<u8> {
    Msg::new().msg(2, &Msg::new().msg(1, &wire::seconds(IDLE_SECS)).bytes(2, cursor)).into_bytes()
}

/// `RecvMessageResponse {1 ReceivedMessage {1 body, 2 sender, 4 cursor, 5 time}}`.
pub fn received(body: &[u8], sender: &str, cursor: &str, now: u64) -> Vec<u8> {
    let m = Msg::new().bytes(1, body).bytes(2, sender).bytes(4, cursor).msg(5, &wire::seconds(now));
    Msg::new().msg(1, &m).into_bytes()
}

// ---- what is played when ---------------------------------------------------------------------

/// The `current_time` a schedule call asks for: field 2 of the league's, 3 of the others'.
pub fn asked_time(path: &str, body: &[u8]) -> Option<u64> {
    let time = wire::bytes_field(body, if path == LEAGUE_SCHEDULES { 2 } else { 3 }).ok()??;
    wire::varint_field(time, 1).ok()?
}

/// The target a schedule call names (`tenants/<t>/targets/<id>`), under the real `tenant`.
pub fn target(tenant: &str, body: &[u8]) -> String {
    let asked = wire::str_field(body, 1).ok().flatten().unwrap_or_default();
    let id = asked.rsplit_once("/targets/").map_or("", |(_, id)| id);
    let plain = !id.is_empty() && id.len() <= 40 && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    format!("{tenant}/targets/{}", if plain { id } else { "default" })
}

/// A rule and the two stages it is played on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ruled {
    pub rule: u32,
    pub stages: [u32; 2],
}

impl Ruled {
    /// `first`: the number of the rule's field, the stages' is the next.
    fn encode(&self, first: u32) -> Msg {
        Msg::new().varint(first, u64::from(self.rule)).bytes(first + 1, packed(self.stages.map(u64::from)))
    }
}

/// One turn of the battles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VsSlot {
    pub number: u64,
    pub start: u64,
    pub end: u64,
    pub regular: [u32; 2],
    /// The series, then the open one.
    pub ranked: [Ruled; 2],
    pub x: Ruled,
    pub league: Ruled,
}

/// One shift. Its weapons are random.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoopSlot {
    pub number: u64,
    pub start: u64,
    pub end: u64,
    pub stage: u32,
    pub boss: String,
    /// The kind of the reward and its number.
    pub reward: (String, u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeasonSlot {
    pub number: u64,
    /// The game's own number of the season.
    pub season: u32,
    pub start: u64,
    pub end: u64,
}

/// Repeated numbers in one field.
fn packed(values: impl IntoIterator<Item = u64>) -> Vec<u8> {
    values.into_iter().fold(Vec::new(), |mut out, mut v| {
        while v >= 0x80 {
            out.push(v as u8 | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
        out
    })
}

/// `{2 repeated schedule, 3 etag}`, as the battles', the shifts' and the seasons' answers are.
fn listed(schedules: impl IntoIterator<Item = Msg>) -> Vec<u8> {
    let m = schedules.into_iter().fold(Msg::new(), |m, s| m.msg(2, &s));
    let tag = etag(&m.0);
    m.bytes(3, tag).into_bytes()
}

fn etag(content: &[u8]) -> String {
    let mut h = DefaultHasher::new();
    h.write(content);
    format!("{:016x}", h.finish())
}

/// The answer to [`VS_SCHEDULES`]. `set` names the whole of the schedules: the game takes the lists of one set only.
/// It wants 5 to 12 turns: the present one, the next two and more.
pub fn vs_schedules(target: &str, set: &str, slots: &[VsSlot]) -> Vec<u8> {
    listed(slots.iter().map(|s| {
        let m = Msg::new()
            .bytes(1, format!("{target}/vsSchedules/{}", s.number))
            .msg(2, &wire::seconds(s.start))
            .msg(3, &wire::seconds(s.end))
            .msg(4, &Msg::new().bytes(1, packed(s.regular.map(u64::from))));
        let m = s.ranked.iter().fold(m, |m, r| m.msg(5, &r.encode(1)));
        m.msg(6, &s.x.encode(1)).msg(7, &s.league.encode(2)).bytes(8, set)
    }))
}

/// The answer to [`COOP_SCHEDULES`]: the present shift and at least the next two.
pub fn coop_schedules(target: &str, set: &str, slots: &[CoopSlot]) -> Vec<u8> {
    const RANDOM: u64 = -1i64 as u64;
    listed(slots.iter().map(|s| {
        let shift = Msg::new()
            .varint(1, u64::from(s.stage))
            .bytes(2, &s.boss)
            .bytes(3, packed([RANDOM; 4]))
            .varint(4, RANDOM)
            .bytes(5, &s.reward.0)
            .varint(6, u64::from(s.reward.1));
        Msg::new()
            .bytes(1, format!("{target}/coopSchedules/{}", s.number))
            .bytes(3, set)
            .msg(4, &wire::seconds(s.start))
            .msg(5, &wire::seconds(s.end))
            .msg(6, &shift)
            .bytes(9, compact_time(s.start))
            .msg(10, &wire::seconds(s.start))
    }))
}

/// The answer to [`SEASON_SCHEDULES`]. The game takes the last one for the present one.
pub fn season_schedules(tenant: &str, set: &str, slots: &[SeasonSlot]) -> Vec<u8> {
    listed(slots.iter().map(|s| {
        Msg::new()
            .bytes(1, format!("{tenant}/seasonSchedules/{}", s.number))
            .varint(2, u64::from(s.season))
            .msg(4, &wire::seconds(s.start))
            .msg(5, &wire::seconds(s.end))
            .bytes(7, set)
    }))
}

/// The answer to [`VS_PARAMS`]: `start` is the present turn's.
pub fn vs_params(target: &str, set: &str, start: u64, attributes: &Fields) -> Vec<u8> {
    listed([Msg::new()
        .bytes(1, format!("{target}/vsParams/current"))
        .msg(2, &wire::seconds(start))
        .msg(3, &wire::seconds(start))
        .msg(4, &attributes.encode())
        .bytes(5, set)])
}

/// The answer to [`FEST_SCHEDULE`]: the festival `id`, for every one of `regions`. `times`: when it opens, starts, is
/// halfway, ends and closes. The game wants one even when none is near: without it its lobby lacks a part.
pub fn fest_schedule(tenant: &str, id: &str, regions: &[&str], target: &str, times: [u64; 5]) -> Vec<u8> {
    let m = Msg::new().bytes(1, format!("{tenant}/festSchedules/{id}")).bytes(2, format!("{tenant}/fests/{id}"));
    let m = regions.iter().fold(m, |m, r| m.bytes(3, r)).bytes(4, target);
    let table = times.iter().zip(1..).fold(Msg::new(), |m, (t, n)| m.msg(n, &wire::seconds(*t)));
    let shown = Msg::new().msg(1, &wire::seconds(times[0])).msg(2, &wire::seconds(times[4]));
    let m = regions.iter().fold(m.msg(7, &table), |m, r| m.msg(8, &Msg::new().bytes(1, r).msg(2, &shown)));
    Msg::new().msg(1, &m).into_bytes()
}

/// The parts of an [`INITIALIZE_ATTRIBUTES`] request: a player's first record of something.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FirstRecord {
    /// Of the shifts; else of the battles.
    pub coop: bool,
    pub season: Option<u64>,
    /// The first rating of the open battles, which the game works out itself.
    pub rate: Option<f64>,
    /// The ranked rules (0 to 3) to begin a rating of, and those to begin an X one of.
    pub rules: Vec<usize>,
    pub x_rules: Vec<usize>,
    pub shift: Option<String>,
    pub grade: Option<u64>,
}

pub fn first_record(body: &[u8]) -> Result<FirstRecord> {
    let part = |n| wire::bytes_field(body, n);
    let number = |n| part(n)?.map_or(Ok(None), |p| wire::varint_field(p, 1));
    let coop = part(15)?.is_some() || part(16)?.is_some() || part(17)?.is_some();
    let shift = part(16)?.map_or(Ok(None), |p| wire::str_field(p, 1))?;
    let rate = part(6)?.and_then(|p| wire::fields(p).flatten().find_map(|f| if let (2, wire::Field::Fixed64(v)) = f { Some(f64::from_bits(v)) } else { None }));
    // The first battles, even when the game leaves out a rating of 0.
    let rate = rate.or(part(6)?.map(|_| 0.0));
    let four = |first: u32| (0..4).filter(|n| matches!(part(first + n), Ok(Some(_)))).map(|n| n as usize).collect();
    Ok(FirstRecord { coop, season: number(6)?.or(number(18)?), rate, rules: four(7), x_rules: four(11), shift, grade: number(17)? })
}

/// The answer to [`INITIALIZE_ATTRIBUTES`]: `{1 attributes, 2 the document that has them}`.
pub fn initialized(attributes: &Fields, document: &str) -> Vec<u8> {
    Msg::new().msg(1, &attributes.encode()).bytes(2, document).into_bytes()
}

/// The fields a [`CREATE_FEST_POWER`] request `{2 {2 fields}}` begins the record with.
pub fn fest_power_fields(body: &[u8]) -> Result<Fields> {
    let record = wire::bytes_field(body, 2)?.unwrap_or_default();
    Fields::decode(wire::bytes_field(record, 2)?.unwrap_or_default())
}

/// The answer to [`CREATE_FEST_POWER`]: `{1 name, 2 fields, 3 create time, 4 update time, 5 the document that has it}`.
pub fn fest_power(name: &str, fields: &Fields, now: u64, document: &str) -> Vec<u8> {
    let at = wire::seconds(now);
    Msg::new().bytes(1, name).msg(2, &fields.encode()).msg(3, &at).msg(4, &at).bytes(5, document).into_bytes()
}

/// `YYYYMMDDhhmmss` in UTC, what a shift is known by.
fn compact_time(secs: u64) -> String {
    let (days, rest) = ((secs / 86_400) as i64, secs % 86_400);
    // Days to a date, in years that begin in March.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}{month:02}{:02}{:02}{:02}{:02}", doy - (153 * mp + 2) / 5 + 1, rest / 3_600, rest / 60 % 60, rest % 60)
}

/// The answer to [`RUN_QUERY`] when no document matches: `RunQueryResponse {3 read time}`.
pub fn no_documents(now: u64) -> Vec<u8> {
    Msg::new().msg(3, &wire::seconds(now)).into_bytes()
}

// ---- a player's save -------------------------------------------------------------------------

/// A player's save as the server keeps it. Its data stays as the game wrote it, byte for byte, where a write does not
/// change it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SaveRecord {
    /// The encoded map.
    pub data: Vec<u8>,
    /// Milliseconds since 1970.
    pub created: u64,
    pub updated: u64,
}

/// `Timestamp {1 seconds, 2 nanoseconds}`.
fn stamp(ms: u64) -> Msg {
    let m = wire::seconds(ms / 1000);
    match ms % 1000 {
        0 => m,
        rest => m.varint(2, rest * 1_000_000),
    }
}

fn read_stamp(buf: &[u8]) -> Result<u64> {
    let secs = wire::varint_field(buf, 1)?.unwrap_or(0);
    Ok(secs.saturating_mul(1000).saturating_add(wire::varint_field(buf, 2)?.unwrap_or(0) / 1_000_000))
}

impl SaveRecord {
    /// A new one from a [`CREATE_SAVE`] request `{3 SaveRecord {2 data}}`.
    pub fn create(body: &[u8], now: f64) -> Result<Self> {
        let record = wire::bytes_field(body, 3)?.unwrap_or_default();
        let ms = (now * 1000.0) as u64;
        Ok(Self { data: merge(&[], wire::bytes_field(record, 2)?.unwrap_or_default())?, created: ms, updated: ms })
    }

    /// The changes of a [`WRITE_SAVE`] request `{5 SaveRecord {2 data}}`.
    pub fn write(&mut self, body: &[u8], now: f64) -> Result<()> {
        let record = wire::bytes_field(body, 5)?.unwrap_or_default();
        self.data = merge(&self.data, wire::bytes_field(record, 2)?.unwrap_or_default())?;
        self.touch(now);
        Ok(())
    }

    /// Changes of the server's own.
    pub fn set(&mut self, changes: &Fields) -> Result<()> {
        self.data = merge(&self.data, &changes.encode().0)?;
        Ok(())
    }

    /// Whether the data has the text `key` at its top.
    pub fn text(&self, key: &str) -> Option<String> {
        let value = entries(&self.data).ok()?.into_iter().find(|(k, _)| *k == key.as_bytes())?.1;
        wire::str_field(value, 7).ok()?
    }

    /// The time of a write always grows: the game's next write names it.
    pub fn touch(&mut self, now: f64) {
        self.updated = ((now * 1000.0) as u64).max(self.updated + 1);
    }

    /// `SaveRecord {1 name, 2 data, 3 create time, 4 update time}`: what the game is sent, and what a server can keep.
    pub fn encode(&self, tenant: &str, user: &str) -> Vec<u8> {
        Msg::new()
            .bytes(1, format!("{tenant}/saveRecords/{user}"))
            .bytes(2, &self.data)
            .msg(3, &stamp(self.created))
            .msg(4, &stamp(self.updated))
            .into_bytes()
    }

    pub fn decode(buf: &[u8]) -> Result<Self> {
        let time = |n| wire::bytes_field(buf, n)?.ok_or(WireError("a save without its times")).and_then(read_stamp);
        Ok(Self { data: wire::bytes_field(buf, 2)?.unwrap_or_default().to_vec(), created: time(3)?, updated: time(4)? })
    }

    /// The answer to [`WRITE_SAVE`].
    pub fn written(&self) -> Vec<u8> {
        Msg::new().msg(1, &stamp(self.updated)).into_bytes()
    }

    /// The answer to [`CHANGE_USER_NAME`]: `identifier` is the four digits behind the name.
    pub fn renamed(&self, identifier: &str) -> Vec<u8> {
        Msg::new().bytes(1, identifier).msg(2, &stamp(self.updated)).msg(3, &stamp(self.updated)).into_bytes()
    }
}

/// The name a [`CHANGE_USER_NAME`] request asks for.
pub fn asked_user_name(body: &[u8]) -> Option<String> {
    wire::str_field(body, 2).ok().flatten()
}

/// A map's entries `{1 repeated {1 key, 2 Value}}`, encoded.
fn entries(map: &[u8]) -> Result<Vec<(&[u8], &[u8])>> {
    wire::repeated_bytes(map, 1)?
        .into_iter()
        .map(|e| Ok((wire::bytes_field(e, 1)?.unwrap_or_default(), wire::bytes_field(e, 2)?.unwrap_or_default())))
        .collect()
}

fn map_of(entries: impl IntoIterator<Item = (impl AsRef<[u8]>, impl AsRef<[u8]>)>) -> Msg {
    entries.into_iter().fold(Msg::new(), |m, (k, v)| m.msg(1, &Msg::new().bytes(1, k).bytes(2, v)))
}

/// `partial` over the map `stored`: maps merge at every depth, anything else replaces.
pub fn merge(stored: &[u8], partial: &[u8]) -> Result<Vec<u8>> {
    merge_at(stored, partial, 0)
}

fn merge_at(stored: &[u8], partial: &[u8], depth: usize) -> Result<Vec<u8>> {
    if depth > MAX_DEPTH {
        return Err(WireError("values nested too deep"));
    }
    let mut out: Vec<(&[u8], Vec<u8>)> = entries(stored)?.into_iter().map(|(k, v)| (k, v.to_vec())).collect();
    let mut at: HashMap<&[u8], usize> = out.iter().enumerate().map(|(i, (k, _))| (*k, i)).collect();
    for (key, value) in entries(partial)? {
        let old = at.get(key).map(|i| out[*i].1.as_slice());
        let new = match (wire::bytes_field(value, 10)?, old.map(|v| wire::bytes_field(v, 10)).transpose()?.flatten()) {
            (Some(partial), Some(stored)) => Msg::new().bytes(10, merge_at(stored, partial, depth + 1)?).0,
            _ => kept(value, depth + 1)?,
        };
        match at.get(key) {
            Some(i) => out[*i].1 = new,
            None => {
                at.insert(key, out.len());
                out.push((key, new));
            }
        }
    }
    Ok(map_of(out).0)
}

/// A value as it is kept: an empty list as null, at every depth.
fn kept(value: &[u8], depth: usize) -> Result<Vec<u8>> {
    if depth > MAX_DEPTH {
        return Err(WireError("values nested too deep"));
    }
    if let Some(list) = wire::bytes_field(value, 9)? {
        let items = wire::repeated_bytes(list, 1)?;
        if items.is_empty() {
            return Ok(Msg::new().varint(1, 0).0);
        }
        let list = items.into_iter().try_fold(Msg::new(), |m, v| Ok(m.bytes(1, kept(v, depth + 1)?)))?;
        return Ok(Msg::new().msg(9, &list).0);
    }
    if let Some(map) = wire::bytes_field(value, 10)? {
        let map = entries(map)?.into_iter().map(|(k, v)| Ok((k, kept(v, depth + 1)?))).collect::<Result<Vec<_>>>()?;
        return Ok(Msg::new().msg(10, &map_of(map)).0);
    }
    Ok(value.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Value;

    fn map(entries: &[(&str, Value)]) -> Fields {
        Fields(entries.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect())
    }

    #[test]
    fn a_cursor_only_grows() {
        let mut c = Cursor::default();
        assert_eq!(c.next(1_800_000_000.5), r#"{"v":1,"t":"1800000000500-0"}"#);
        assert_eq!(c.next(1_800_000_000.5), r#"{"v":1,"t":"1800000000500-1"}"#);
        assert_eq!(c.next(1_700_000_000.0), r#"{"v":1,"t":"1800000000500-2"}"#, "the clock went back");
        assert_eq!(c.next(1_800_000_001.0), r#"{"v":1,"t":"1800000001000-0"}"#);
    }

    #[test]
    fn times_are_written_as_the_game_reads_them() {
        assert_eq!(compact_time(0), "19700101000000");
        assert_eq!(compact_time(1_709_210_096), "20240229123456");
        assert_eq!(compact_time(1_798_761_599), "20261231235959");
    }

    #[test]
    fn a_target_is_named_under_its_tenant() {
        let body = |t: &str| Msg::new().bytes(1, t).0;
        assert_eq!(target("tenants/t", &body("tenants/current/targets/default")), "tenants/t/targets/default");
        assert_eq!(target("tenants/t", &body("tenants/current/targets/a/b")), "tenants/t/targets/default");
        assert_eq!(target("tenants/t", &[]), "tenants/t/targets/default");
    }

    #[test]
    fn a_write_merges_maps_and_replaces_the_rest() {
        let raw_time = Value::Raw(Msg::new().msg(6, &wire::seconds(5).varint(2, 7)).0);
        let lobby = map(&[("seen", Value::Bool(true)), ("list", Value::List(vec![Value::Int(1)]))]);
        let stored = map(&[("rank", Value::Int(3)), ("at", raw_time.clone()), ("lobby", Value::Map(lobby))]);
        let change = map(&[("list", Value::List(vec![])), ("new", Value::Int(2))]);
        let partial = map(&[("rank", Value::Int(4)), ("lobby", Value::Map(change))]);
        let got = merge(&stored.encode().0, &partial.encode().0).unwrap();
        let null = Value::Raw(vec![8, 0]);
        let lobby = map(&[("seen", Value::Bool(true)), ("list", null), ("new", Value::Int(2))]);
        let want = map(&[("rank", Value::Int(4)), ("at", raw_time), ("lobby", Value::Map(lobby))]);
        assert_eq!(got, want.encode().0, "a time keeps its nanoseconds");
    }

    #[test]
    fn a_save_that_nests_too_deep_is_refused() {
        let mut v = Value::Int(1).encode().0;
        for _ in 0..3_000 {
            v = Msg::new().msg(10, &map_of([(b"k", v)])).0;
        }
        let data = map_of([(b"k", v)]).0;
        assert!(merge(&[], &data).is_err());
        assert!(merge(&data, &data).is_err());
    }

    #[test]
    fn a_save_is_kept_whole_and_its_time_grows() {
        let data = map(&[("UserName", Value::str("Ana")), ("n", Value::Int(1))]).encode();
        let body = Msg::new().bytes(1, "tenants/current").msg(3, &Msg::new().msg(2, &data)).0;
        let mut save = SaveRecord::create(&body, 1_800_000_000.25).unwrap();
        assert_eq!((save.data.clone(), save.text("UserName").as_deref()), (data.0, Some("Ana")));
        let write = Msg::new().msg(5, &Msg::new().msg(2, &map(&[("n", Value::Int(2))]).encode())).0;
        save.write(&write, 1_700_000_000.0).unwrap();
        assert_eq!(save.updated, 1_800_000_000_251);
        assert_eq!(SaveRecord::decode(&save.encode("tenants/t", "u")).unwrap(), save);
        assert!(SaveRecord::decode(b"").is_err());
    }
}
