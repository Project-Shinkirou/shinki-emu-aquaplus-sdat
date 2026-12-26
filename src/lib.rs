use std::io::{Error, ErrorKind, Result};

mod archive;
pub mod audio;
pub use archive::Archive;
mod config;
mod gpu;
mod graphics;
mod host;
mod movie;
mod patch;
mod portrait;
mod presentation;
mod runtime;
mod text;
pub mod texture;
mod vm;
pub mod white_album;

fn invalid() -> Error {
    ErrorKind::InvalidData.into()
}

fn take<'a>(src: &mut &'a [u8], len: usize) -> Result<&'a [u8]> {
    let (head, rest) = src.split_at_checked(len).ok_or_else(invalid)?;
    *src = rest;
    Ok(head)
}

fn word(src: &mut &[u8]) -> Result<u32> {
    Ok(u32::from_le_bytes(take(src, 4)?.try_into().unwrap()))
}

fn string<'a>(src: &mut &'a [u8]) -> Result<&'a [u8]> {
    let len = src.iter().position(|&b| b == 0).ok_or_else(invalid)?;
    Ok(&take(src, len + 1)?[..len])
}

pub struct Pack<'a> {
    data: &'a [u8],
    names: &'a [u8],
    records: &'a [u8],
}

impl<'a> Pack<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        let mut chunks = data;
        let mut names = None;
        let mut records = None;
        while names.is_none() || records.is_none() {
            let tag = take(&mut chunks, 20)?;
            let size = word(&mut chunks)? as usize;
            let body = take(&mut chunks, size.checked_sub(24).ok_or_else(invalid)?)?;
            match tag {
                b"Filename            " => names = Some(body),
                b"Pack                " => records = Some(body),
                _ => (),
            }
            if names.is_none() || records.is_none() {
                take(&mut chunks, (8 - size % 8) % 8)?;
            }
        }
        let names = names.unwrap();
        let mut records = records.unwrap();
        let count = word(&mut records)? as usize;
        if records.len() / 8 != count || names.len() / 4 < count {
            return Err(invalid());
        }
        Ok(Self {
            data,
            names,
            records,
        })
    }

    pub fn entries(&self) -> impl Iterator<Item = Result<(&'a [u8], &'a [u8])>> + '_ {
        self.index().map(|entry| {
            let (name, start, size) = entry?;
            let bytes = self
                .data
                .get(start..)
                .and_then(|s| s.get(..size))
                .ok_or_else(invalid)?;
            Ok((name, bytes))
        })
    }

    fn index(&self) -> impl Iterator<Item = Result<(&'a [u8], usize, usize)>> + '_ {
        let mut table = self.names;
        self.records.as_chunks::<8>().0.iter().map(move |record| {
            let mut rec = record.as_slice();
            let offset = word(&mut table)? as usize;
            if offset < self.records.len() / 2 {
                return Err(invalid());
            }
            let name = string(&mut self.names.get(offset..).ok_or_else(invalid)?)?;
            let start = word(&mut rec)? as usize;
            let size = word(&mut rec)? as usize;
            Ok((name, start, size))
        })
    }
}

#[derive(Debug, PartialEq)]
pub enum Token<'a> {
    Integer(i32),
    Text {
        kind: u8,
        id: u32,
        line: u16,
        field: u8,
        bytes: &'a [u8],
    },
    Symbol(u8),
}

impl<'a> Token<'a> {
    fn read(src: &mut &'a [u8]) -> Result<Self> {
        Ok(match take(src, 1)?[0] {
            0 => Self::Integer(word(src)? as i32),
            kind @ (8 | 15) => Self::Text {
                kind,
                id: word(src)?,
                line: u16::from_le_bytes(take(src, 2)?.try_into().unwrap()),
                field: take(src, 1)?[0],
                bytes: string(src)?,
            },
            tag => Self::Symbol(tag),
        })
    }
}

pub struct Instruction<'a> {
    pub command: Token<'a>,
    pub args: Vec<Token<'a>>,
}

impl<'a> Instruction<'a> {
    pub fn read(src: &mut &'a [u8]) -> Result<Self> {
        let mut cursor = *src;
        let command = Token::read(&mut cursor)?;
        let count = take(&mut cursor, 1)?[0];
        let args = (0..count)
            .map(|_| Token::read(&mut cursor))
            .collect::<Result<_>>()?;
        *src = cursor;
        Ok(Self { command, args })
    }
}
