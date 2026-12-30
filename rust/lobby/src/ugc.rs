// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 anarqz and contributors. Part of npln-protocol: https://github.com/anarqz/npln-protocol
// Free software under the GNU AGPL v3 or later (LICENSE), with the terms in ADDITIONAL-TERMS.md.
//! Messages of `nn.npln.ugcstore.v1`: documents with named fields, and a file attached to one.
//!
//! The Core keeps no such documents. A game's rules answer these calls ([`crate::GameRules::answers`]) from whatever
//! they keep them in, and this is what they need for it: what a request asks for, how a write changes a document, which
//! documents a query finds, and the answers. A document's fields stay encoded, as the game wrote them: a value of a
//! kind that is not known here comes back byte for byte.

use std::cmp::Ordering;

use crate::value::{Value, MAX_DEPTH};
use crate::wire::{self, Field, Msg, Result, WireError};

pub use crate::toyohr::{GET_DOCUMENT, RUN_QUERY};
pub const COMMIT: &str = "/nn.npln.ugcstore.v1.Ugcstore/CommitDocuments";
pub const BULK_GET: &str = "/nn.npln.ugcstore.v1.Ugcstore/BulkGetDocuments";
/// Where to send a file, before the commit that attaches it.
pub const ISSUE_UPLOAD: &str = "/nn.npln.ugcstore.v1.Ugcstore/IssueUploadUri";
/// Where to fetch a document's file.
pub const ISSUE_ATTACHMENT: &str = "/nn.npln.ugcstore.v1.Ugcstore/IssueAttachmentUri";
/// The same, for as many as the game asks for on one stream.
pub const BULK_ISSUE_ATTACHMENT: &str = "/nn.npln.ugcstore.v1.Ugcstore/BulkIssueAttachmentUri";

/// The longest path of a document, and the most writes of a commit.
pub const MAX_PATH: usize = 512;
pub const MAX_WRITES: usize = 100;

/// The path of the document `tenants/<t>/documents/<path>`: segments, none of them empty, `.` or `..`.
pub fn path(name: &str) -> Option<&str> {
    let (tenant, path) = name.strip_prefix("tenants/")?.split_once("/documents/")?;
    let plain = |s: &str| !s.is_empty() && s != "." && s != ".." && !s.contains(|c: char| c.is_control());
    (!tenant.contains('/') && path.len() <= MAX_PATH && path.split('/').all(plain)).then_some(path)
}

/// Milliseconds since 1970 as a `Timestamp`, and back.
pub fn stamp(ms: u64) -> Msg {
    match ms % 1000 {
        0 => wire::seconds(ms / 1000),
        rest => wire::seconds(ms / 1000).varint(2, rest * 1_000_000),
    }
}

pub fn read_stamp(buf: &[u8]) -> Result<u64> {
    let seconds = wire::varint_field(buf, 1)?.unwrap_or(0);
    Ok(seconds.saturating_mul(1000).saturating_add(wire::varint_field(buf, 2)?.unwrap_or(0) / 1_000_000))
}

// ---- fields ----------------------------------------------------------------------------------

/// The parts of a field's path: `a.b`, and `` `a.b` `` for a name with a dot in it.
fn parts(path: &str) -> Vec<String> {
    let (mut out, mut quoted) = (vec![String::new()], false);
    for c in path.chars() {
        match c {
            '`' => quoted = !quoted,
            '.' if !quoted => out.push(String::new()),
            c => out.last_mut().expect("never empty").push(c),
        }
    }
    out
}

/// The value at `path` in the encoded map `fields`, encoded.
pub fn get<'a>(fields: &'a [u8], path: &str) -> Result<Option<&'a [u8]>> {
    let mut map = fields;
    let parts = parts(path);
    for (n, part) in parts.iter().enumerate() {
        let entry = wire::repeated_bytes(map, 1)?.into_iter().find(|e| matches!(wire::bytes_field(e, 1), Ok(Some(k)) if k == part.as_bytes()));
        let Some(value) = entry.map(|e| wire::bytes_field(e, 2)).transpose()?.flatten() else { return Ok(None) };
        if n + 1 == parts.len() {
            return Ok(Some(value));
        }
        let Some(inner) = wire::bytes_field(value, 10)? else { return Ok(None) };
        map = inner;
    }
    Ok(None)
}

/// The text at `path`, when it is one.
pub fn text(fields: &[u8], path: &str) -> Option<String> {
    wire::str_field(get(fields, path).ok()??, 7).ok()?
}

/// `fields` with `value` at `path`, or with nothing there. The rest stays as it is, in its order.
pub fn set(fields: &[u8], path: &str, value: Option<&[u8]>) -> Result<Vec<u8>> {
    let parts = parts(path);
    if parts.len() > MAX_DEPTH {
        return Err(WireError("a path too deep"));
    }
    set_at(fields, &parts, value)
}

fn set_at(fields: &[u8], path: &[String], value: Option<&[u8]>) -> Result<Vec<u8>> {
    let (first, rest) = (path[0].as_bytes(), &path[1..]);
    let entry = |v: &[u8]| Msg::new().bytes(1, first).bytes(2, v);
    let new = |old: Option<&[u8]>| -> Result<Option<Vec<u8>>> {
        if rest.is_empty() {
            return Ok(value.map(<[u8]>::to_vec));
        }
        let inner = old.map(|v| wire::bytes_field(v, 10)).transpose()?.flatten();
        if inner.is_none() && value.is_none() {
            return Ok(old.map(<[u8]>::to_vec));
        }
        Ok(Some(Msg::new().bytes(10, set_at(inner.unwrap_or_default(), rest, value)?).0))
    };
    let (mut out, mut seen) = (Msg::new(), false);
    for e in wire::repeated_bytes(fields, 1)? {
        if wire::bytes_field(e, 1)?.unwrap_or_default() != first {
            out = out.bytes(1, e);
        } else if !std::mem::replace(&mut seen, true) {
            if let Some(v) = new(Some(wire::bytes_field(e, 2)?.unwrap_or_default()))? {
                out = out.msg(1, &entry(&v));
            }
        }
    }
    if !seen {
        if let Some(v) = new(None)? {
            out = out.msg(1, &entry(&v));
        }
    }
    Ok(out.0)
}

/// Whether `fields` is a map all the way down, and not nested too deep: what a store checks before it keeps one.
pub fn check(fields: &[u8]) -> Result<()> {
    crate::value::Fields::decode(fields).map(|_| ())
}

/// The paths of a `FieldMask`; `None`: the whole document.
fn mask(buf: Option<&[u8]>) -> Result<Option<Vec<String>>> {
    let paths = wire::repeated_bytes(buf.unwrap_or_default(), 1)?;
    let mut out = Vec::new();
    for p in paths {
        let p = String::from_utf8_lossy(p);
        match p.trim() {
            "" | "*" | "fields" | "fields.*" => return Ok(None),
            "name" | "create_time" | "update_time" => {}
            p => out.push(p.strip_prefix("fields.").unwrap_or(p).to_owned()),
        }
    }
    Ok((!out.is_empty()).then_some(out))
}

/// Only what `mask` names of `fields`.
fn masked(fields: &[u8], mask: Option<&[String]>) -> Result<Vec<u8>> {
    let Some(mask) = mask else { return Ok(fields.to_vec()) };
    mask.iter().try_fold(Vec::new(), |out, p| match get(fields, p)? {
        Some(v) => set(&out, p, Some(v)),
        None => Ok(out),
    })
}

// ---- documents -------------------------------------------------------------------------------

/// A stored document. `name` is the whole one, the times are in milliseconds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stored {
    pub name: String,
    pub fields: Vec<u8>,
    pub created: u64,
    pub updated: u64,
}

impl Stored {
    /// `Document {1 name, 2 fields, 3 create time, 4 update time}`.
    pub fn encode(&self) -> Msg {
        Msg::new().bytes(1, &self.name).bytes(2, &self.fields).msg(3, &stamp(self.created)).msg(4, &stamp(self.updated))
    }
}

/// What a request for one document asks for: its name, and the fields wanted.
pub struct Wanted {
    pub name: String,
    mask: Option<Vec<String>>,
}

impl Wanted {
    pub fn answer(&self, mut document: Stored) -> Result<Vec<u8>> {
        document.fields = masked(&document.fields, self.mask.as_deref())?;
        Ok(document.encode().0)
    }
}

/// `GetDocumentRequest {1 name, 2 read mask}`.
pub fn get_request(body: &[u8]) -> Result<Wanted> {
    Ok(Wanted { name: wire::str_field(body, 1)?.unwrap_or_default(), mask: mask(wire::bytes_field(body, 2)?)? })
}

/// `BulkGetDocumentsRequest {1 parent, 2 repeated name, 3 read mask}`.
pub fn bulk_get_request(body: &[u8]) -> Result<Vec<Wanted>> {
    let names = wire::repeated_bytes(body, 2)?;
    if names.len() > MAX_WRITES {
        return Err(WireError("too many documents"));
    }
    let mask = mask(wire::bytes_field(body, 3)?)?;
    Ok(names.into_iter().map(|n| Wanted { name: String::from_utf8_lossy(n).into_owned(), mask: mask.clone() }).collect())
}

/// One message of its answer: `{1 found | 2 missing, 4 read time}`.
pub fn bulk_got(wanted: &Wanted, document: Option<Stored>, now: u64) -> Result<Vec<u8>> {
    let m = match document {
        Some(d) => Msg::new().bytes(1, wanted.answer(d)?),
        None => Msg::new().bytes(2, &wanted.name),
    };
    Ok(m.msg(4, &stamp(now)).0)
}

// ---- writes ----------------------------------------------------------------------------------

/// What must hold for a write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Exists(bool),
    /// Last written at this time, in milliseconds.
    Updated(u64),
}

impl When {
    /// `Precondition {1 exists | 2 update time}`.
    fn read(buf: Option<&[u8]>) -> Result<Option<Self>> {
        let Some(buf) = buf else { return Ok(None) };
        if let Some(e) = wire::varint_field(buf, 1)? {
            return Ok(Some(Self::Exists(e != 0)));
        }
        Ok(wire::bytes_field(buf, 2)?.map(read_stamp).transpose()?.map(Self::Updated))
    }

    /// Whether it holds for a document last written at `updated`, or for none.
    pub fn holds(self, updated: Option<u64>) -> bool {
        match self {
            Self::Exists(e) => e == updated.is_some(),
            Self::Updated(at) => updated == Some(at),
        }
    }
}

/// Where the file of an attachment is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    Here(Vec<u8>),
    /// At the address an [`ISSUE_UPLOAD`] gave.
    At(String),
}

/// One write of a commit. Names are whole ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Write {
    Update { name: String, fields: Vec<u8>, mask: Option<Vec<String>>, when: Option<When> },
    Delete { name: String, when: Option<When> },
    Attach { name: String, content: Content, mime: String, when: Option<When> },
    Detach { name: String },
    Transform { name: String, transforms: Vec<Transform> },
}

impl Write {
    pub fn name(&self) -> &str {
        match self {
            Self::Update { name, .. } | Self::Delete { name, .. } | Self::Attach { name, .. } | Self::Detach { name } | Self::Transform { name, .. } => name,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Time,
    Add,
    Highest,
    Lowest,
}

/// A change the server works out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transform {
    path: String,
    change: Change,
    by: Vec<u8>,
}

/// The writes of a `CommitDocumentsRequest {1 tenant, 2 repeated write}`.
pub fn commit(body: &[u8]) -> Result<Vec<Write>> {
    let ops = wire::repeated_bytes(body, 2)?;
    if ops.len() > MAX_WRITES {
        return Err(WireError("too many writes"));
    }
    ops.into_iter().map(write).collect()
}

fn write(op: &[u8]) -> Result<Write> {
    let (number, op) = match wire::fields(op).next().transpose()? {
        Some((n, Field::Bytes(b))) => (n, b),
        _ => return Err(WireError("an empty write")),
    };
    let text = |n| Ok::<_, WireError>(wire::str_field(op, n)?.unwrap_or_default());
    Ok(match number {
        1 => {
            let document = wire::bytes_field(op, 1)?.unwrap_or_default();
            let fields = wire::bytes_field(document, 2)?.unwrap_or_default().to_vec();
            check(&fields)?;
            Write::Update {
                name: wire::str_field(document, 1)?.unwrap_or_default(),
                fields,
                mask: mask(wire::bytes_field(op, 2)?)?,
                when: When::read(wire::bytes_field(op, 3)?)?,
            }
        }
        2 => Write::Delete { name: text(1)?, when: When::read(wire::bytes_field(op, 2)?)? },
        3 => {
            let when = wire::varint_field(op, 3)?.map(|e| When::Exists(e != 0));
            Write::Attach { name: text(1)?, content: Content::Here(wire::bytes_field(op, 2)?.unwrap_or_default().to_vec()), mime: text(4)?, when }
        }
        4 => Write::Detach { name: text(1)? },
        5 => Write::Attach { name: text(1)?, content: Content::At(text(2)?), mime: text(3)?, when: None },
        6 => Write::Transform { name: text(1)?, transforms: transforms(op)? },
        _ => return Err(WireError("an unknown write")),
    })
}

/// `{2 repeated {1 path, 2 the time | 3 add | 4 highest | 5 lowest | 6 add}, 3 repeated {1 path, 2 add}}`.
fn transforms(op: &[u8]) -> Result<Vec<Transform>> {
    let mut out = Vec::new();
    for (list, kinds) in [(2, &[(3, Change::Add), (4, Change::Highest), (5, Change::Lowest), (6, Change::Add)][..]), (3, &[(2, Change::Add)][..])] {
        for t in wire::repeated_bytes(op, list)? {
            let path = wire::str_field(t, 1)?.unwrap_or_default();
            let mut found = kinds.iter().filter_map(|(n, c)| wire::bytes_field(t, *n).transpose().map(|b| b.map(|b| (*c, b.to_vec()))));
            let (change, by) = match found.next().transpose()? {
                Some(f) => f,
                None if list == 2 && wire::varint_field(t, 2)?.is_some() => (Change::Time, Vec::new()),
                None => return Err(WireError("an unknown change")),
            };
            out.push(Transform { path, change, by });
        }
    }
    Ok(out)
}

/// The fields after a [`Write::Update`] of `new` over `old`.
pub fn updated(old: &[u8], new: &[u8], mask: Option<&[String]>) -> Result<Vec<u8>> {
    match mask {
        None => Ok(new.to_vec()),
        Some(mask) => mask.iter().try_fold(old.to_vec(), |out, p| set(&out, p, get(new, p)?)),
    }
}

/// The fields after the changes of a [`Write::Transform`], and the new value of each.
pub fn transformed(old: &[u8], transforms: &[Transform], now: u64) -> Result<(Vec<u8>, Vec<Vec<u8>>)> {
    let mut fields = old.to_vec();
    let mut values = Vec::new();
    for t in transforms {
        let old = get(&fields, &t.path)?.map(<[u8]>::to_vec);
        let value = match (t.change, old) {
            (Change::Time, _) => Msg::new().msg(6, &stamp(now)).0,
            (Change::Add, old) => match (old.as_deref().map(Value::decode).transpose()?, Value::decode(&t.by)?) {
                (Some(Value::Int(a)), Value::Int(b)) => Value::Int(a.saturating_add(b)).encode().0,
                (Some(Value::Int(a)), Value::Double(b)) => Value::Double(a as f64 + b).encode().0,
                (Some(Value::Double(a)), Value::Int(b)) => Value::Double(a + b as f64).encode().0,
                (Some(Value::Double(a)), Value::Double(b)) => Value::Double(a + b).encode().0,
                _ => t.by.clone(),
            },
            (Change::Highest, Some(old)) if order(&old, &t.by).is_ge() => old,
            (Change::Lowest, Some(old)) if order(&old, &t.by).is_le() => old,
            (Change::Highest | Change::Lowest, _) => t.by.clone(),
        };
        fields = set(&fields, &t.path, Some(&value))?;
        values.push(value);
    }
    Ok((fields, values))
}

/// The answer to a commit: for each write, the values its changes made.
pub fn committed(results: &[Vec<Vec<u8>>], now: u64) -> Vec<u8> {
    let at = stamp(now);
    let m = results.iter().fold(Msg::new(), |m, values| m.msg(1, &values.iter().fold(Msg::new().msg(1, &at), |r, v| r.bytes(2, v))));
    m.msg(2, &at).0
}

// ---- files -----------------------------------------------------------------------------------

/// The document whose file an [`ISSUE_ATTACHMENT`] asks for.
pub fn attachment_request(body: &[u8]) -> Result<String> {
    Ok(wire::str_field(body, 1)?.unwrap_or_default())
}

/// The answer to it, and to an [`ISSUE_UPLOAD`]: an address, or an empty one for no file.
pub fn address(uri: &str) -> Vec<u8> {
    Msg::new().bytes(1, uri).0
}

// ---- queries ---------------------------------------------------------------------------------

/// A `RunQueryRequest {1 parent, 2 query}`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    /// The path of the document the collections are below; empty: the top.
    pub parent: String,
    /// The collections, and whether those further down count.
    from: Vec<(String, bool)>,
    filter: Option<Filter>,
    order: Vec<(String, bool)>,
    limit: Option<usize>,
    offset: usize,
    mask: Option<Vec<String>>,
    /// It goes on from an earlier one's end, which is not kept: it finds nothing more.
    goes_on: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Filter {
    All(Vec<Filter>),
    Null(String),
    Nan(String),
    Field { path: String, op: u64, value: Vec<u8> },
}

impl Query {
    pub fn read(body: &[u8]) -> Result<Self> {
        let parent = wire::str_field(body, 1)?.unwrap_or_default();
        let parent = match parent.trim_end_matches('/').split_once("/documents") {
            Some((_, "")) => String::new(),
            Some((_, rest)) if rest.starts_with('/') => rest[1..].to_owned(),
            _ => return Err(WireError("a query below no documents")),
        };
        let q = wire::bytes_field(body, 2)?.unwrap_or_default();
        let field = |f: &[u8]| wire::str_field(wire::bytes_field(f, 1)?.unwrap_or_default(), 2).map(Option::unwrap_or_default);
        let from = wire::repeated_bytes(q, 2)?;
        let from = from.into_iter().map(|c| Ok((wire::str_field(c, 2)?.unwrap_or_default(), wire::varint_field(c, 3)? == Some(1))));
        let select = wire::bytes_field(q, 1)?.map(|s| wire::repeated_bytes(s, 1)).transpose()?.unwrap_or_default();
        let select = select.into_iter().map(|f| wire::str_field(f, 2).map(Option::unwrap_or_default)).collect::<Result<Vec<_>>>()?;
        Ok(Self {
            parent,
            from: from.collect::<Result<_>>()?,
            filter: wire::bytes_field(q, 3)?.map(|f| Filter::read(f, 0)).transpose()?,
            order: wire::repeated_bytes(q, 4)?.into_iter().map(|o| Ok((field(o)?, wire::varint_field(o, 2)? == Some(2)))).collect::<Result<_>>()?,
            limit: wire::bytes_field(q, 5)?.map(|l| wire::varint_field(l, 1)).transpose()?.map(|l| l.unwrap_or(0) as usize),
            offset: wire::varint_field(q, 6)?.unwrap_or(0) as usize,
            mask: (!select.is_empty()).then_some(select),
            goes_on: wire::bytes_field(q, 7)?.is_some() || wire::bytes_field(q, 8)?.is_some(),
        })
    }

    fn takes(&self, path: &str, fields: &[u8]) -> bool {
        let below = if self.parent.is_empty() { Some(path) } else { path.strip_prefix(&self.parent).and_then(|p| p.strip_prefix('/')) };
        let segments: Vec<&str> = below.unwrap_or_default().split('/').collect();
        let n = segments.len();
        let is_in = n >= 2 && n % 2 == 0 && self.from.iter().any(|(c, deep)| (n == 2 || *deep) && segments[n - 2] == c);
        is_in && self.filter.as_ref().is_none_or(|f| f.takes(fields)) && self.order.iter().all(|(p, _)| p == "__name__" || matches!(get(fields, p), Ok(Some(_))))
    }

    /// The messages that answer it, from `documents` (each with its path): one for each found, at most `most`; one that
    /// says when, for none.
    pub fn answer<'a>(&self, documents: impl IntoIterator<Item = (&'a str, &'a Stored)>, most: usize, now: u64) -> Result<Vec<Vec<u8>>> {
        let mut found: Vec<_> = documents.into_iter().filter(|(p, d)| !self.goes_on && self.takes(p, &d.fields)).collect();
        found.sort_by(|(p, a), (q, b)| {
            let by = self.order.iter().map(|(path, down)| {
                let o = match (path.as_str(), get(&a.fields, path), get(&b.fields, path)) {
                    ("__name__", ..) => p.cmp(q),
                    (_, Ok(Some(a)), Ok(Some(b))) => order(a, b),
                    _ => Ordering::Equal,
                };
                if *down { o.reverse() } else { o }
            });
            by.fold(Ordering::Equal, Ordering::then).then_with(|| p.cmp(q))
        });
        let at = stamp(now);
        let some = found.into_iter().skip(self.offset).take(self.limit.unwrap_or(most).min(most));
        let answers = some.map(|(_, d)| {
            let document = Stored { fields: masked(&d.fields, self.mask.as_deref())?, ..d.clone() };
            Ok(Msg::new().msg(1, &document.encode()).msg(3, &at).0)
        });
        let answers = answers.collect::<Result<Vec<_>>>()?;
        Ok(if answers.is_empty() { vec![crate::toyohr::no_documents(now / 1000)] } else { answers })
    }
}

impl Filter {
    fn read(buf: &[u8], depth: usize) -> Result<Self> {
        if depth > MAX_DEPTH {
            return Err(WireError("filters nested too deep"));
        }
        let path = |f: Option<&[u8]>| wire::str_field(f.unwrap_or_default(), 2).map(Option::unwrap_or_default);
        match wire::fields(buf).next().transpose()? {
            Some((1, Field::Bytes(all))) => Ok(Self::All(wire::repeated_bytes(all, 2)?.into_iter().map(|f| Self::read(f, depth + 1)).collect::<Result<_>>()?)),
            Some((2, Field::Bytes(f))) => Ok(Self::Field {
                path: path(wire::bytes_field(f, 1)?)?,
                op: wire::varint_field(f, 2)?.unwrap_or(0),
                value: wire::bytes_field(f, 3)?.unwrap_or_default().to_vec(),
            }),
            Some((3, Field::Bytes(f))) => match (wire::varint_field(f, 1)?, path(wire::bytes_field(f, 2)?)?) {
                (Some(2), p) => Ok(Self::Nan(p)),
                (Some(3), p) => Ok(Self::Null(p)),
                _ => Err(WireError("an unknown filter")),
            },
            _ => Err(WireError("an unknown filter")),
        }
    }

    fn takes(&self, fields: &[u8]) -> bool {
        let at = |p: &str| get(fields, p).ok().flatten();
        let list = |v: &[u8]| -> Vec<Vec<u8>> {
            let items = wire::bytes_field(v, 9).ok().flatten().unwrap_or_default();
            wire::repeated_bytes(items, 1).unwrap_or_default().into_iter().map(<[u8]>::to_vec).collect()
        };
        let has = |l: &[Vec<u8>], v: &[u8]| l.iter().any(|i| order(i, v).is_eq());
        match self {
            Self::All(all) => all.iter().all(|f| f.takes(fields)),
            Self::Null(p) => at(p).is_some_and(|v| rank(v) == 0),
            Self::Nan(p) => at(p).and_then(number).is_some_and(f64::is_nan),
            Self::Field { path, op, value } => {
                let Some(v) = at(path) else { return false };
                let (o, same) = (order(v, value), rank(v) == rank(value));
                match op {
                    1 => same && o.is_lt(),
                    2 => same && o.is_le(),
                    3 => same && o.is_gt(),
                    4 => same && o.is_ge(),
                    5 => o.is_eq(),
                    6 => o.is_ne(),
                    7 => has(&list(v), value),
                    8 => has(&list(value), v),
                    9 => list(value).iter().any(|w| has(&list(v), w)),
                    10 => !has(&list(value), v),
                    _ => false,
                }
            }
        }
    }
}

/// Which kind of value it is, in the order kinds are sorted: null, truths, numbers, times, texts, bytes, the rest.
fn rank(value: &[u8]) -> u32 {
    match wire::fields(value).next() {
        None | Some(Err(_) | Ok((1, _))) => 0,
        Some(Ok((2, _))) => 1,
        Some(Ok((3..=5, _))) => 2,
        Some(Ok((n, _))) => n - 3,
    }
}

fn number(value: &[u8]) -> Option<f64> {
    match wire::fields(value).next()?.ok()? {
        (3, Field::Varint(v)) => Some(v as i64 as f64),
        (4, Field::Fixed32(v)) => Some(f64::from(f32::from_bits(v))),
        (5, Field::Fixed64(v)) => Some(f64::from_bits(v)),
        _ => None,
    }
}

/// How two encoded values sort.
fn order(a: &[u8], b: &[u8]) -> Ordering {
    let first = |v| wire::fields(v).next().and_then(Result::ok).map(|(_, f)| f);
    rank(a).cmp(&rank(b)).then_with(|| match (first(a), first(b)) {
        (Some(Field::Varint(x)), Some(Field::Varint(y))) => (x as i64).cmp(&(y as i64)),
        (Some(Field::Bytes(x)), Some(Field::Bytes(y))) if rank(a) == 3 => {
            let time = |t| (wire::varint_field(t, 1).ok().flatten().unwrap_or(0) as i64, wire::varint_field(t, 2).ok().flatten().unwrap_or(0));
            time(x).cmp(&time(y))
        }
        (Some(Field::Bytes(x)), Some(Field::Bytes(y))) => x.cmp(y),
        _ => match (number(a), number(b)) {
            (Some(x), Some(y)) => x.total_cmp(&y),
            _ => Ordering::Equal,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Fields;

    fn map(f: &[(&str, Value)]) -> Vec<u8> {
        Fields(f.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect()).encode().0
    }
    fn int(n: i64) -> Vec<u8> {
        Value::Int(n).encode().0
    }

    #[test]
    fn a_path_is_below_a_tenants_documents() {
        assert_eq!(path("tenants/current/documents/users/a/x/b"), Some("users/a/x/b"));
        for bad in ["", "x", "tenants/t/documents/", "tenants/t/documents/a//b", "tenants/t/documents/a/../b", "tenants/t/x/documents/a", "documents/a/b"] {
            assert_eq!(path(bad), None, "{bad}");
        }
        assert_eq!(path(&format!("tenants/t/documents/{}", "a".repeat(MAX_PATH + 1))), None);
    }

    #[test]
    fn a_field_is_read_and_set_at_any_depth_and_the_rest_keeps_its_bytes() {
        // A time with nanoseconds, which `Value` does not keep.
        let time = Msg::new().msg(6, &wire::seconds(5).varint(2, 7)).0;
        let doc = map(&[("at", Value::Raw(time.clone())), ("m", Value::Map(Fields::new().with("a", Value::Int(1)).with("b.c", Value::Int(2))))]);
        assert_eq!(get(&doc, "m.a").unwrap(), Some(&int(1)[..]));
        assert_eq!(get(&doc, "m.`b.c`").unwrap(), Some(&int(2)[..]));
        assert_eq!((get(&doc, "m.x").unwrap(), get(&doc, "at.x").unwrap()), (None, None));
        let new = set(&doc, "m.a", Some(&int(9))).unwrap();
        let new = set(&new, "n.deep", Some(&int(3))).unwrap();
        assert_eq!((get(&new, "at").unwrap(), get(&new, "m.a").unwrap(), get(&new, "n.deep").unwrap()), (Some(&time[..]), Some(&int(9)[..]), Some(&int(3)[..])));
        let gone = set(&set(&new, "m.a", None).unwrap(), "no.such", None).unwrap();
        assert_eq!((get(&gone, "m.a").unwrap(), get(&gone, "no").unwrap()), (None, None));
        assert!(get(&gone, "m.`b.c`").unwrap().is_some());
    }

    #[test]
    fn a_commit_is_read_as_the_game_writes_it() {
        let name = "tenants/current/documents/posts/1";
        let fields = map(&[("n", Value::Int(1))]);
        let update = Msg::new().msg(1, &Msg::new().bytes(1, name).bytes(2, &fields)).msg(3, &Msg::new().varint(1, 0));
        let import = Msg::new().bytes(1, name).bytes(2, "https://x/files/up/1").bytes(3, "image/png");
        let unset = Msg::new().bytes(1, name).varint(3, 1);
        let changes = Msg::new().bytes(1, name).msg(2, &Msg::new().bytes(1, "at").varint(2, 1)).msg(2, &Msg::new().bytes(1, "n").bytes(3, int(4)));
        let ops = [(1, update), (5, import), (4, unset), (6, changes)];
        let body = ops.iter().fold(Msg::new().bytes(1, "tenants/current"), |m, (n, op)| m.msg(2, &Msg::new().msg(*n, op)));
        let writes = commit(&body.0).unwrap();
        assert!(writes.iter().all(|w| w.name() == name));
        assert_eq!(writes[0], Write::Update { name: name.into(), fields: fields.clone(), mask: None, when: Some(When::Exists(false)) });
        assert!(matches!(&writes[1], Write::Attach { content: Content::At(u), mime, .. } if u.ends_with("up/1") && mime == "image/png"));
        let Write::Transform { transforms, .. } = &writes[3] else { panic!() };
        let (after, values) = transformed(&fields, transforms, 1_500).unwrap();
        assert_eq!((get(&after, "n").unwrap(), values.len()), (Some(&int(5)[..]), 2));
        assert_eq!(read_stamp(wire::bytes_field(&values[0], 6).unwrap().unwrap()).unwrap(), 1_500);

        assert!(commit(&Msg::new().bytes(2, "").0).is_err() && commit(&Msg::new().msg(2, &Msg::new().bytes(9, "")).0).is_err());
        let many = (0..=MAX_WRITES).fold(Msg::new(), |m, _| m.msg(2, &Msg::new().bytes(4, "")));
        assert!(commit(&many.0).is_err());
        assert!(When::Updated(5).holds(Some(5)) && !When::Updated(5).holds(None) && !When::Exists(false).holds(Some(1)));
    }

    #[test]
    fn a_mask_changes_only_what_it_names() {
        let (old, new) = (map(&[("a", Value::Int(1)), ("b", Value::Int(2))]), map(&[("a", Value::Int(7)), ("c", Value::Int(8))]));
        assert_eq!(updated(&old, &new, None).unwrap(), new);
        let m: Vec<String> = ["a", "b"].map(str::to_owned).into();
        assert_eq!(updated(&old, &new, Some(&m)).unwrap(), map(&[("a", Value::Int(7))]), "b is not in the write, and goes");
    }

    #[test]
    fn many_documents_are_asked_for_at_once_with_the_fields_wanted() {
        let mask = Msg::new().bytes(1, "a");
        let asked = bulk_get_request(&Msg::new().bytes(2, "x/1").bytes(2, "x/2").msg(3, &mask).0).unwrap();
        let stored = Stored { name: "x/1".into(), fields: map(&[("a", Value::Int(1)), ("b", Value::Int(2))]), created: 1, updated: 2 };
        let found = bulk_got(&asked[0], Some(stored), 5_000).unwrap();
        assert_eq!(wire::bytes_field(wire::bytes_field(&found, 1).unwrap().unwrap(), 2).unwrap(), Some(&map(&[("a", Value::Int(1))])[..]));
        assert_eq!(wire::str_field(&bulk_got(&asked[1], None, 5_000).unwrap(), 2).unwrap().as_deref(), Some("x/2"));
    }

    #[test]
    fn a_query_finds_sorts_and_limits() {
        let doc = |n: i64, on: bool| Stored { name: format!("d{n}"), fields: map(&[("n", Value::Int(n)), ("on", Value::Bool(on))]), created: 1, updated: 1 };
        let docs = [("users/a/r/1", doc(1, true)), ("users/a/r/2", doc(-2, true)), ("users/a/r/3", doc(3, false)), ("users/b/r/4", doc(4, true)), ("users/a/r/1/s/5", doc(5, true))];
        let field = |p: &str| Msg::new().bytes(2, p);
        let is_on = Msg::new().msg(2, &Msg::new().msg(1, &field("on")).varint(2, 5).msg(3, &Value::Bool(true).encode()));
        let query = Msg::new().msg(2, &Msg::new().bytes(2, "r")).msg(3, &is_on).msg(4, &Msg::new().msg(1, &field("n")).varint(2, 2));
        let ask = |q: &Msg| {
            let q = Query::read(&Msg::new().bytes(1, "tenants/current/documents/users/a").msg(2, q).0).unwrap();
            let found = q.answer(docs.iter().map(|(p, d)| (*p, d)), 100, 9_000).unwrap();
            found.iter().filter_map(|m| wire::str_field(wire::bytes_field(m, 1).unwrap()?, 1).unwrap()).collect::<Vec<_>>()
        };
        assert_eq!(ask(&query), ["d1", "d-2"], "one's own, the highest first");
        assert_eq!(ask(&query.clone().msg(5, &Msg::new().varint(1, 1))), ["d1"]);
        assert_eq!(ask(&query.clone().varint(6, 1)), ["d-2"]);
        assert!(ask(&query.msg(7, &Msg::new())).is_empty());
        let none = Query::read(&Msg::new().bytes(1, "tenants/current/documents").0).unwrap().answer([], 100, 9_000).unwrap();
        assert_eq!(none, [crate::toyohr::no_documents(9)]);
        assert!(Query::read(&[]).is_err());
    }
}
