//! The wire of a game played by several computers of one network (see `online.rs`): who is
//! connected, and the messages between them. Whatever comes from it is from a stranger: every size
//! has a limit, and what does not make sense ends the connection.

use crate::runtime::{InputState, News};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::mpsc::{channel, sync_channel, Receiver, SyncSender, TryRecvError, TrySendError};
use std::time::Duration;

/// Where a host listens when nothing else is said.
pub const PORT: u16 = 47470;
/// Both sides must speak the same version.
pub const PROTOCOL: u32 = 1;
/// How long one side may be silent before the other gives up: enough to load a large level.
const PATIENCE: Duration = Duration::from_secs(30);
/// The largest message: a level with everything changed, and what the hands of a player do.
const MOST_NEWS: usize = 32 << 20;
const MOST_HANDS: usize = 16 << 10;
/// Messages waiting to go out. One who does not keep up gets fewer pictures, not older ones.
const WAITING: usize = 3;

/// From the host to a guest.
#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub enum ToGuest {
    /// They are in, as this player.
    Welcome { player: u8 },
    /// They cannot come in.
    Sorry(Sorry),
    /// A scene begins. `print` is of the scene as it is in the file: both must have the same.
    Level { file: String, print: u64 },
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub enum Sorry {
    Full,
    OtherVersion,
}

/// From a guest to the host.
#[derive(Serialize, Deserialize, Debug)]
pub enum ToHost {
    Hello { protocol: u32 },
    Hands(Hands),
}

/// What a player did since the last message.
#[derive(Serialize, Deserialize, Default, Debug, Clone)]
#[serde(default)]
pub struct Hands {
    down: Vec<String>,
    pressed: Vec<String>,
    released: Vec<String>,
    /// How far the mouse went, and its wheel.
    mouse: [f32; 3],
    pad: [f32; 6],
}

impl Hands {
    pub fn of(input: &InputState) -> Hands {
        let list = |names: &std::collections::HashSet<String>| names.iter().cloned().collect();
        Hands { down: list(&input.down), pressed: list(&input.pressed), released: list(&input.released), mouse: [input.mouse_dx, input.mouse_dy, input.scroll], pad: input.pad }
    }

    /// Adds it to what the player did in this frame.
    pub fn add_to(self, input: &mut InputState) {
        let number = |n: f32, most: f32| if n.is_finite() { n.clamp(-most, most) } else { 0.0 };
        let names = |list: Vec<String>| list.into_iter().filter(|n| n.len() <= 32).take(64);
        input.down = names(self.down).collect();
        input.pressed.extend(names(self.pressed));
        input.released.extend(names(self.released));
        input.mouse_dx += number(self.mouse[0], 1e4);
        input.mouse_dy += number(self.mouse[1], 1e4);
        input.scroll += number(self.mouse[2], 1e4);
        input.pad = self.pad.map(|n| number(n, 1.0));
        input.connected = true;
    }
}

/// Position, rotation (degrees) and scale of an object, from its parent.
pub type Place = [f32; 9];

/// How the scene is at some instant, as what changed since the last one.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Frame {
    /// The clock of the host.
    pub clock: f64,
    /// The time of the game, that may be slower or stopped, and the seconds since it started.
    pub time: f64,
    pub real_time: f64,
    pub moves: Vec<(u64, Place)>,
    /// Everything that is not a move: it changes seldom.
    pub news: Option<Box<News>>,
}

/// Something that the other side said.
#[derive(Debug)]
pub enum Heard {
    Word(ToGuest),
    /// With when it came.
    Frame(Frame, std::time::Instant),
}

// ---- messages as bytes: their size, what they are, and then text (JSON) or a frame ----

const TEXT: u8 = 0;
const FRAME: u8 = 1;

fn message(kind: u8, fill: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut out = vec![0, 0, 0, 0, kind];
    fill(&mut out);
    let size = (out.len() - 4) as u32;
    out[..4].copy_from_slice(&size.to_le_bytes());
    out
}

fn text(what: &impl Serialize) -> Vec<u8> {
    message(TEXT, |out| serde_json::to_writer(out, what).unwrap_or_default())
}

/// The parts of a place that moved from another one, as three bits.
fn parts(place: &Place, from: Option<&Place>) -> u8 {
    let Some(from) = from else { return 7 };
    (0..3).filter(|i| place[i * 3..i * 3 + 3] != from[i * 3..i * 3 + 3]).map(|i| 1 << i).sum()
}

impl Frame {
    /// `known`: where the other side has each object. Only what changed is written.
    pub fn write(&self, known: impl Fn(u64) -> Option<Place>) -> Vec<u8> {
        message(FRAME, |out| {
            for n in [self.clock, self.time, self.real_time] {
                out.extend(n.to_le_bytes());
            }
            out.extend((self.moves.len() as u32).to_le_bytes());
            for (id, place) in &self.moves {
                let parts = parts(place, known(*id).as_ref());
                out.extend(id.to_le_bytes());
                out.push(parts);
                for i in (0..3).filter(|i| parts & 1 << i != 0) {
                    place[i * 3..i * 3 + 3].iter().for_each(|n| out.extend(n.to_le_bytes()));
                }
            }
            if let Some(news) = &self.news {
                serde_json::to_writer(out, news).unwrap_or_default();
            }
        })
    }

    pub fn read(mut data: &[u8], known: &mut std::collections::HashMap<u64, Place>) -> Option<Frame> {
        fn take<const N: usize>(data: &mut &[u8]) -> Option<[u8; N]> {
            let (now, rest) = data.split_first_chunk::<N>()?;
            *data = rest;
            Some(*now)
        }
        let mut second = || Some(f64::from_le_bytes(take(&mut data)?)).filter(|n| n.is_finite());
        let (clock, time, real_time) = (second()?, second()?, second()?);
        let mut moves = vec![];
        for _ in 0..u32::from_le_bytes(take(&mut data)?) {
            let id = u64::from_le_bytes(take(&mut data)?);
            let [parts] = take(&mut data)?;
            let mut place = known.get(&id).copied().or((parts == 7).then_some([0.0; 9]))?;
            for i in (0..9).filter(|i| parts & 1 << (i / 3) != 0) {
                place[i] = f32::from_le_bytes(take(&mut data)?);
            }
            if place.iter().any(|n| !n.is_finite()) {
                return None;
            }
            known.insert(id, place);
            moves.push((id, place));
        }
        let news = if data.is_empty() { None } else { Some(serde_json::from_slice(data).ok()?) };
        Some(Frame { clock, time, real_time, moves, news })
    }
}

/// One message, with its kind.
fn receive(from: &mut impl Read, most: usize) -> std::io::Result<Vec<u8>> {
    let mut size = [0; 4];
    from.read_exact(&mut size)?;
    let size = u32::from_le_bytes(size) as usize;
    if size == 0 || size > most {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    // (memory comes as the bytes do, and not because a stranger said there would be many)
    let mut data = vec![];
    from.take(size as u64).read_to_end(&mut data)?;
    if data.len() < size { Err(std::io::ErrorKind::UnexpectedEof.into()) } else { Ok(data) }
}

// ---- connections: one thread reads and one writes, for the game never to wait ----

/// A connection, and what comes from the other side.
pub struct Link<T> {
    stream: TcpStream,
    out: SyncSender<Vec<u8>>,
    inbox: Receiver<T>,
    /// Bytes sent (for measuring).
    pub sent: u64,
}

impl<T: Send + 'static> Link<T> {
    fn new(stream: TcpStream, most: usize, mut read: impl FnMut(&[u8]) -> Option<T> + Send + 'static) -> std::io::Result<Link<T>> {
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(PATIENCE))?;
        stream.set_write_timeout(Some(PATIENCE))?;
        let (out, sending) = sync_channel::<Vec<u8>>(WAITING);
        let (coming, inbox) = sync_channel(1024);
        let (mut reader, mut writer) = (stream.try_clone()?, stream.try_clone()?);
        std::thread::spawn(move || {
            while let Some(what) = receive(&mut reader, most).ok().and_then(|data| read(&data)) {
                if coming.send(what).is_err() {
                    break;
                }
            }
            // (there may still be something to say to the other side, like why they cannot come in:
            // it is who writes that closes the door)
        });
        std::thread::spawn(move || {
            while let Ok(data) = sending.recv() {
                if writer.write_all(&data).is_err() {
                    break;
                }
            }
            writer.shutdown(Shutdown::Both).ok();
        });
        Ok(Link { stream, out, inbox, sent: 0 })
    }

    /// What came. `Err`: the other side is gone.
    pub fn next(&self) -> Result<Option<T>, ()> {
        match self.inbox.try_recv() {
            Ok(what) => Ok(Some(what)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(()),
        }
    }

    /// Whether it went on its way: not when the ones before are still waiting.
    fn send(&mut self, data: Vec<u8>) -> bool {
        let size = data.len() as u64;
        let goes = match self.out.try_send(data) {
            Ok(()) => true,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
        };
        self.sent += if goes { size } else { 0 };
        goes
    }
}

impl<T> Drop for Link<T> {
    fn drop(&mut self) {
        // (what is on its way is still written; the reader stops at once)
        self.stream.shutdown(Shutdown::Read).ok();
    }
}

impl Link<ToHost> {
    pub fn say(&mut self, what: &ToGuest) -> bool {
        self.send(text(what))
    }

    pub fn show(&mut self, frame: &Frame, known: impl Fn(u64) -> Option<Place>) -> bool {
        self.send(frame.write(known))
    }

    pub fn address(&self) -> String {
        self.stream.peer_addr().map(|a| a.ip().to_string()).unwrap_or_default()
    }
}

impl Link<Heard> {
    pub fn say(&mut self, what: &ToHost) -> bool {
        self.send(text(what))
    }
}

/// The door of a host: who knocks comes out of it.
pub struct Door {
    pub port: u16,
    knocking: Receiver<Link<ToHost>>,
    /// Told to close by the drop of the door.
    open: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Door {
    pub fn open(port: u16) -> std::io::Result<Door> {
        let listener = TcpListener::bind(("0.0.0.0", port))?;
        let port = listener.local_addr()?.port();
        let (send, knocking) = channel();
        let open = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let still = open.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if !still.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let read = |data: &[u8]| data.strip_prefix(&[TEXT]).and_then(|d| serde_json::from_slice(d).ok());
                match stream.and_then(|s| Link::new(s, MOST_HANDS, read)) {
                    Ok(link) => {
                        if send.send(link).is_err() {
                            break;
                        }
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(50)),
                }
            }
        });
        Ok(Door { port, knocking, open })
    }

    pub fn next(&self) -> Option<Link<ToHost>> {
        self.knocking.try_recv().ok()
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.open.store(false, std::sync::atomic::Ordering::Relaxed);
        // (it only looks when somebody knocks)
        TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], self.port)), Duration::from_millis(200)).ok();
    }
}

/// Connects to a host, in another thread: `address` is `192.168.0.10` or `192.168.0.10:47470`.
pub fn knock(address: &str) -> Receiver<Result<Link<Heard>, String>> {
    let (send, answer) = channel();
    let address = if address.contains(':') { address.to_string() } else { format!("{address}:{PORT}") };
    std::thread::spawn(move || {
        let connect = || -> std::io::Result<Link<Heard>> {
            let mut last = std::io::Error::from(std::io::ErrorKind::NotFound);
            for place in address.to_socket_addrs()? {
                match TcpStream::connect_timeout(&place, Duration::from_secs(5)) {
                    Ok(stream) => {
                        let mut known = Default::default();
                        let mut link = Link::new(stream, MOST_NEWS, move |data| match data.split_first()? {
                            (&TEXT, data) => {
                                let word = serde_json::from_slice(data).ok()?;
                                if matches!(word, ToGuest::Level { .. }) {
                                    known = std::collections::HashMap::new();
                                }
                                Some(Heard::Word(word))
                            }
                            (&FRAME, data) => Frame::read(data, &mut known).map(|f| Heard::Frame(f, std::time::Instant::now())),
                            _ => None,
                        })?;
                        link.say(&ToHost::Hello { protocol: PROTOCOL });
                        return Ok(link);
                    }
                    Err(e) => last = e,
                }
            }
            Err(last)
        };
        send.send(connect().map_err(|e| e.to_string())).ok();
    });
    answer
}

/// The address of this computer in its network, for the others to write.
pub fn own_address() -> Option<String> {
    // (nothing is sent: it only asks the system which way it would go)
    let way = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    way.connect("192.0.2.1:9").ok()?;
    way.local_addr().ok().map(|a| a.ip().to_string()).filter(|a| a != "0.0.0.0")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn frames_only_carry_what_changed() {
        let still = [1.0, 2.0, 3.0, 0.0, 90.0, 0.0, 1.0, 1.0, 1.0];
        let mut moved = still;
        moved[1] = 2.5;
        let frame = Frame { clock: 5.0, time: 4.5, real_time: 4.75, moves: vec![(7, moved), (9, still)], news: None };
        let mut here = HashMap::from([(7, still)]);
        let bytes = frame.write(|id| (id == 7).then_some(still));
        // three times, how many, and then an object with one part and another with all three
        assert_eq!(bytes.len(), 5 + 24 + 4 + (9 + 12) + (9 + 36));
        assert_eq!(Frame::read(&bytes[5..], &mut here).unwrap(), frame);
        assert_eq!(here, HashMap::from([(7, moved), (9, still)]));
        // an object that is not known must come whole, and numbers must be numbers
        assert!(Frame::read(&bytes[5..], &mut HashMap::new()).is_none());
        let mad = Frame { moves: vec![(7, [f32::NAN; 9])], ..Default::default() };
        assert!(Frame::read(&mad.write(|_| None)[5..], &mut here).is_none());
    }

    #[test]
    fn rubbish_from_the_network_is_refused() {
        // cut anywhere, or with any byte changed, it is refused or read, and nothing breaks
        let frame = Frame { clock: 1.0, moves: vec![(1, [1.0; 9]), (2, [2.0; 9])], news: Some(Box::default()), ..Default::default() };
        let bytes = frame.write(|_| None);
        for cut in 5..bytes.len() {
            Frame::read(&bytes[5..cut], &mut HashMap::new());
        }
        for i in 5..bytes.len() {
            for bit in 0..8 {
                let mut other = bytes.clone();
                other[i] ^= 1 << bit;
                Frame::read(&other[5..], &mut HashMap::new());
            }
        }
        // a size that is a lie takes no memory
        assert!(receive(&mut &[255u8, 255, 255, 255, 0][..], MOST_NEWS).is_err());
        assert!(receive(&mut &[0u8, 0, 0, 1, 0, 1, 2][..], MOST_NEWS).is_err());
        assert!(receive(&mut &[0u8, 0, 0, 0][..], MOST_NEWS).is_err());
        // hands with too much in them
        let mut input = InputState::default();
        let hands = Hands { down: (0..5000).map(|i| i.to_string()).collect(), pressed: vec!["x".repeat(100), "jump".into()], mouse: [f32::NAN, f32::INFINITY, 1e30], pad: [9.0; 6], ..Default::default() };
        hands.add_to(&mut input);
        assert_eq!((input.down.len(), input.pressed.len(), input.mouse_dx, input.scroll, input.pad), (64, 1, 0.0, 1e4, [1.0; 6]));
    }

    fn wait(mut done: impl FnMut() -> bool) -> bool {
        (0..2000).any(|_| {
            std::thread::sleep(Duration::from_millis(2));
            done()
        })
    }

    #[test]
    fn two_sides_meet_talk_and_part() {
        let door = Door::open(0).unwrap();
        let answer = knock(&format!("127.0.0.1:{}", door.port));
        let mut guest = answer.recv().unwrap().unwrap();
        let mut host = None;
        assert!(wait(|| { host = door.next(); host.is_some() }));
        let mut host = host.unwrap();
        assert!(wait(|| matches!(host.next(), Ok(Some(ToHost::Hello { protocol: PROTOCOL })))));
        assert!(host.say(&ToGuest::Welcome { player: 2 }));
        assert!(wait(|| matches!(guest.next(), Ok(Some(Heard::Word(ToGuest::Welcome { player: 2 }))))));
        guest.say(&ToHost::Hands(Hands { pressed: vec!["jump".into()], ..Default::default() }));
        assert!(wait(|| matches!(host.next(), Ok(Some(ToHost::Hands(h))) if h.pressed == ["jump"])));
        // one who does not read is not waited for. (A guest has a thread that always reads)
        let deaf = TcpStream::connect(("127.0.0.1", door.port)).unwrap();
        let mut link = None;
        assert!(wait(|| { link = door.next(); link.is_some() }));
        let much = Frame { moves: (0..200_000).map(|i| (i, [0.5; 9])).collect(), ..Default::default() };
        assert!((0..20).any(|_| !link.as_mut().unwrap().show(&much, |_| None)));
        drop((deaf, link));
        drop(host);
        assert!(wait(|| loop { match guest.next() { Err(()) => return true, Ok(None) => return false, Ok(Some(_)) => {} } }));
        // nobody there
        assert!(knock("127.0.0.1:1").recv().unwrap().is_err());
        // somebody who does not speak this language is let go
        let mut stranger = TcpStream::connect(("127.0.0.1", door.port)).unwrap();
        stranger.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        let mut link = None;
        assert!(wait(|| { link = door.next(); link.is_some() }));
        let link = link.unwrap();
        assert!(wait(|| link.next().is_err()));
    }
}
