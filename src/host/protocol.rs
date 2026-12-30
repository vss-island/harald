//! Framing between a Herald client and a session host.
//!
//! Every frame is a one-byte type, a big-endian `u32` payload length, and the
//! payload. A host can outlive the Herald version that started it, so the
//! framing, `Hello` and `Kill` must never change meaning. Bump `VERSION` for
//! any other incompatible change.

use std::io::{self, Read, Write};

pub const VERSION: u16 = 1;

/// Upper bound on a frame, so a corrupt length cannot exhaust memory.
const MAX_FRAME: usize = 64 * 1024 * 1024;
const SNAPSHOT_PART: usize = MAX_FRAME / 2;

/// Client to host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// First frame on a connection.
    Hello { version: u16, cols: u16, rows: u16 },
    Input(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    /// End the program and the host.
    Kill,
}

/// Host to client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Hello { version: u16 },
    /// Discard the current screen, then draw these bytes on an empty one.
    Snapshot { cols: u16, rows: u16, data: Vec<u8> },
    Output(Vec<u8>),
    Resized { cols: u16, rows: u16 },
    Exited { code: i32 },
}

fn frame(kind: u8, parts: &[&[u8]]) -> Vec<u8> {
    let len: usize = parts.iter().map(|p| p.len()).sum();
    let mut out = Vec::with_capacity(5 + len);
    out.push(kind);
    out.extend_from_slice(&(len as u32).to_be_bytes());
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}

fn read_frame(r: &mut impl Read) -> io::Result<(u8, Vec<u8>)> {
    let mut head = [0u8; 5];
    r.read_exact(&mut head)?;
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > MAX_FRAME {
        return Err(invalid("frame too large"));
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload)?;
    Ok((head[0], payload))
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

fn u16_at(p: &[u8], i: usize) -> io::Result<u16> {
    match p.get(i..i + 2) {
        Some(b) => Ok(u16::from_be_bytes([b[0], b[1]])),
        None => Err(invalid("short frame")),
    }
}

fn size(cols: u16, rows: u16) -> [u8; 4] {
    let (c, r) = (cols.to_be_bytes(), rows.to_be_bytes());
    [c[0], c[1], r[0], r[1]]
}

impl Request {
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Request::Hello { version, cols, rows } => {
                frame(1, &[&version.to_be_bytes(), &size(*cols, *rows)])
            }
            Request::Input(data) => frame(2, &[data]),
            Request::Resize { cols, rows } => frame(3, &[&size(*cols, *rows)]),
            Request::Kill => frame(4, &[]),
        }
    }

    pub fn write(&self, w: &mut impl Write) -> io::Result<()> {
        w.write_all(&self.encode())
    }

    pub fn read(r: &mut impl Read) -> io::Result<Self> {
        let (kind, p) = read_frame(r)?;
        Ok(match kind {
            1 => Request::Hello {
                version: u16_at(&p, 0)?,
                cols: u16_at(&p, 2)?,
                rows: u16_at(&p, 4)?,
            },
            2 => Request::Input(p),
            3 => Request::Resize { cols: u16_at(&p, 0)?, rows: u16_at(&p, 2)? },
            4 => Request::Kill,
            _ => return Err(invalid("unknown request")),
        })
    }
}

impl Event {
    /// A snapshot in frames that stay below the size limit. The receiver draws
    /// the rest of a large one like output.
    pub fn snapshot_frames(cols: u16, rows: u16, mut data: Vec<u8>) -> Vec<Vec<u8>> {
        let rest = data.split_off(data.len().min(SNAPSHOT_PART));
        let mut frames = vec![Event::Snapshot { cols, rows, data }.encode()];
        frames.extend(rest.chunks(SNAPSHOT_PART).map(|part| frame(3, &[part])));
        frames
    }

    pub fn encode(&self) -> Vec<u8> {
        match self {
            Event::Hello { version } => frame(1, &[&version.to_be_bytes()]),
            Event::Snapshot { cols, rows, data } => frame(2, &[&size(*cols, *rows), data]),
            Event::Output(data) => frame(3, &[data]),
            Event::Resized { cols, rows } => frame(4, &[&size(*cols, *rows)]),
            Event::Exited { code } => frame(5, &[&code.to_be_bytes()]),
        }
    }

    pub fn read(r: &mut impl Read) -> io::Result<Self> {
        let (kind, mut p) = read_frame(r)?;
        Ok(match kind {
            1 => Event::Hello { version: u16_at(&p, 0)? },
            2 => {
                let (cols, rows) = (u16_at(&p, 0)?, u16_at(&p, 2)?);
                Event::Snapshot { cols, rows, data: p.split_off(4) }
            }
            3 => Event::Output(p),
            4 => Event::Resized { cols: u16_at(&p, 0)?, rows: u16_at(&p, 2)? },
            5 => Event::Exited {
                code: i32::from_be_bytes(
                    p.as_slice().try_into().map_err(|_| invalid("short frame"))?,
                ),
            },
            _ => return Err(invalid("unknown event")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_snapshots_are_split() {
        let data: Vec<u8> = (0..MAX_FRAME + 10).map(|i| (i % 251) as u8).collect();
        let frames = Event::snapshot_frames(80, 24, data.clone()).concat();
        let mut reader = frames.as_slice();
        let mut received = match Event::read(&mut reader).unwrap() {
            Event::Snapshot { cols: 80, rows: 24, data } => data,
            other => panic!("{other:?}"),
        };
        while !reader.is_empty() {
            let Event::Output(part) = Event::read(&mut reader).unwrap() else { panic!() };
            received.extend(part);
        }
        assert!(received == data);
        assert_eq!(Event::snapshot_frames(80, 24, Vec::new()).len(), 1);
    }

    #[test]
    fn requests_round_trip() {
        for req in [
            Request::Hello { version: 1, cols: 300, rows: 50 },
            Request::Input(b"\x03hi".to_vec()),
            Request::Resize { cols: 80, rows: 24 },
            Request::Kill,
        ] {
            assert_eq!(Request::read(&mut req.encode().as_slice()).unwrap(), req);
        }
    }

    #[test]
    fn events_round_trip() {
        for ev in [
            Event::Hello { version: 1 },
            Event::Snapshot { cols: 80, rows: 24, data: b"abc".to_vec() },
            Event::Output(vec![]),
            Event::Resized { cols: 1, rows: 2 },
            Event::Exited { code: -1 },
        ] {
            assert_eq!(Event::read(&mut ev.encode().as_slice()).unwrap(), ev);
        }
    }

    #[test]
    fn rejects_bad_frames() {
        assert!(Request::read(&mut [2u8, 0xff, 0xff, 0xff, 0xff].as_slice()).is_err());
        assert!(Request::read(&mut [1u8, 0, 0, 0, 1, 9].as_slice()).is_err());
        assert!(Event::read(&mut [99u8, 0, 0, 0, 0].as_slice()).is_err());
        assert!(Event::read(&mut [2u8, 0, 0, 0, 1, 9].as_slice()).is_err());
    }
}
