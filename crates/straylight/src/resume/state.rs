use super::*;

/// What keeping an early piece costs, besides its bytes: many tiny ones must hit the limit too.
const PIECE_COST: usize = 64;

pub(super) struct Lane {
    /// first byte, length, bytes this lane had sent by its end
    pieces: VecDeque<(u64, u64, u64)>,
    sent: u64,
    /// how much of `sent` has arrived
    done: u64,
    /// received here, and how many of them we have told
    pub(super) arrived: u64,
    /// bytes per second
    rate: f64,
    measured: (Instant, u64),
    pub(super) last_used: Instant,
}
impl Lane {
    pub(super) fn new() -> Self {
        Self {
            pieces: VecDeque::new(),
            sent: 0,
            done: 0,
            arrived: 0,
            rate: 170e3,
            measured: (Instant::now(), 0),
            last_used: Instant::now(),
        }
    }
    /// About 1.5 s at the lane's own pace: a clogged path must hold little of what others wait
    /// for.
    fn room(&self) -> bool {
        let limit = (self.rate * 1.5).clamp(48e3, 384e3) as u64;
        self.sent - self.done < limit
    }
    fn confirmed(&mut self, done: u64) {
        self.done = self.done.max(done);
        let (at, before) = self.measured;
        let t = at.elapsed().as_secs_f64();
        if t > 0.3 {
            let now = (self.done - before) as f64 / t;
            self.rate = now.max(self.rate * 0.7 + now * 0.3);
            self.measured = (Instant::now(), self.done);
        }
    }
}
pub(super) struct Piece {
    len: u64,
    since: Instant,
    lanes: u8,
}

#[derive(Default)]
pub(super) struct State {
    /// not yet used by the other side; starts at byte `base`
    pub(super) out: VecDeque<u8>,
    pub(super) base: u64,
    /// first byte never sent
    next: u64,
    pub(super) out_ended: bool,
    pub(super) end_used: bool,
    /// pieces whose lane died
    again: BTreeMap<u64, u64>,
    pub(super) flying: BTreeMap<u64, Piece>,
    pub(super) lanes: BTreeMap<u64, Lane>,
    /// we may use several lanes
    pub(super) wide: bool,

    /// received, not yet handed to the program
    pub(super) inbox: VecDeque<u8>,
    /// received too early, something is missing before
    early: BTreeMap<u64, Vec<u8>>,
    /// with [`PIECE_COST`] for each
    early_bytes: usize,
    pub(super) got: u64,
    pub(super) used: u64,
    end_at: Option<u64>,
    pub(super) in_ended: bool,
    /// they may use several lanes
    pub(super) accepts_wide: bool,
}
impl State {
    pub(super) fn out_end(&self) -> u64 {
        self.base + self.out.len() as u64
    }
    pub(super) fn finished(&self) -> bool {
        self.end_used && self.read_all()
    }
    pub(super) fn read_all(&self) -> bool {
        self.in_ended && self.used == self.got
    }
    pub(super) fn acked(&mut self, n: u64) -> Result<()> {
        if n > self.out_end() + u64::from(self.out_ended) {
            return Err(Error::Security("confirmed bytes never sent"));
        }
        if n > self.out_end() {
            self.end_used = true;
        }
        self.arrived_until(n);
        let n = n.min(self.out_end());
        if n > self.base {
            self.out.drain(..(n - self.base) as usize);
            self.base = n;
            self.next = self.next.max(n);
        }
        Ok(())
    }
    /// May be a little old: later confirmations can overtake it on another lane.
    pub(super) fn can_resume_from(&self, n: u64) -> bool {
        n <= self.out_end() + u64::from(self.out_ended)
    }
    pub(super) fn arrived_until(&mut self, n: u64) {
        self.flying.retain(|at, p| at + p.len > n);
        self.again.retain(|at, len| *at + *len > n);
        for l in self.lanes.values_mut() {
            while let Some(&(at, len, done)) = l.pieces.front()
                && at + len <= n
            {
                l.pieces.pop_front();
                l.confirmed(done);
            }
        }
    }
    pub(super) fn got_on(&mut self, lane: u64, n: u64) -> Result<()> {
        let Some(l) = self.lanes.get_mut(&lane) else {
            return Ok(());
        };
        if n > l.sent {
            return Err(Error::Security("confirmed bytes never sent"));
        }
        l.confirmed(n);
        while let Some(&(at, _, done)) = l.pieces.front()
            && done <= n
        {
            l.pieces.pop_front();
            self.flying.remove(&at);
        }
        Ok(())
    }
    /// What to carry next: first byte and length. The end is the number after the last byte.
    pub(super) fn take(&mut self, lane: u64) -> Option<(u64, u64)> {
        let l = self.lanes.get_mut(&lane)?;
        if self.wide && !l.room() {
            return None;
        }
        let out_end = self.base + self.out.len() as u64;
        let (at, len) = if let Some(piece) = self.again.pop_first() {
            piece
        } else if self.next < out_end {
            (self.next, (out_end - self.next).min(CHUNK as u64))
        } else if self.out_ended && !self.end_used && self.next == out_end {
            (out_end, 1)
        } else if self.wide {
            // nothing new: repeat the oldest piece stuck elsewhere, everybody waits for it
            let (at, p) = self.flying.iter_mut().find(|(at, p)| {
                p.since.elapsed() > LATE * u32::from(p.lanes)
                    && l.pieces.iter().all(|(mine, _, _)| mine != *at)
            })?;
            (*at, p.len)
        } else {
            return None;
        };
        self.next = self.next.max(at + len);
        let from = at.max(self.base);
        l.sent += at + len - from;
        l.pieces.push_back((at, len, l.sent));
        l.last_used = Instant::now();
        let p = self.flying.entry(at).or_insert(Piece {
            len,
            since: Instant::now(),
            lanes: 0,
        });
        p.lanes += 1;
        Some((from, at + len - from))
    }
    /// Its pieces go to the other lanes.
    pub(super) fn lane_gone(&mut self, lane: u64) {
        let Some(l) = self.lanes.remove(&lane) else {
            return;
        };
        for (at, len, _) in l.pieces {
            if let Some(p) = self.flying.get_mut(&at) {
                p.lanes -= 1;
                if p.lanes == 0 {
                    self.flying.remove(&at);
                    self.again.insert(at, len);
                }
            }
        }
    }
    /// Skips what we have: lanes may repeat each other.
    pub(super) fn received(&mut self, at: u64, b: &[u8]) -> Result<()> {
        let limit = if self.accepts_wide {
            WIDE_WINDOW
        } else {
            WINDOW
        } as u64;
        let end = at.checked_add(b.len() as u64);
        let end = end.ok_or(Error::Security("impossible piece"))?;
        if b.is_empty() || end <= self.got {
            return Ok(());
        }
        if self.in_ended || self.end_at.is_some_and(|e| end > e) || end > self.used + limit {
            return Err(Error::Security("too many bytes"));
        }
        if at > self.got {
            if !self.accepts_wide {
                return Err(Error::Security("missing bytes"));
            }
            if self.early.get(&at).is_none_or(|x| x.len() < b.len()) {
                self.early_bytes += b.len() + PIECE_COST;
                if self.early_bytes > 2 * WIDE_WINDOW {
                    return Err(Error::Security("too many bytes"));
                }
                let old = self.early.insert(at, b.to_vec());
                self.early_bytes -= old.map_or(0, |x| x.len() + PIECE_COST);
            }
            return Ok(());
        }
        self.append(at, b);
        while let Some(e) = self.early.first_entry()
            && *e.key() <= self.got
        {
            let (at, b) = e.remove_entry();
            self.early_bytes -= b.len() + PIECE_COST;
            self.append(at, &b);
        }
        self.maybe_ended();
        Ok(())
    }
    fn append(&mut self, at: u64, b: &[u8]) {
        let new = b.get((self.got - at) as usize..).unwrap_or_default();
        self.inbox.extend(new);
        self.got += new.len() as u64;
    }
    pub(super) fn ends_at(&mut self, at: u64) -> Result<()> {
        if self.end_at.is_some_and(|e| e == at) {
            return Ok(());
        }
        let beyond = self.early.iter().any(|(a, b)| a + b.len() as u64 > at);
        if self.end_at.is_some() || beyond || at < self.got {
            return Err(Error::Security("two different ends"));
        }
        if at > self.got && !self.accepts_wide {
            return Err(Error::Security("missing bytes"));
        }
        self.end_at = Some(at);
        self.maybe_ended();
        Ok(())
    }
    fn maybe_ended(&mut self) {
        if !self.in_ended && self.end_at == Some(self.got) {
            self.in_ended = true;
            self.got += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_links_do_not_repeat_bytes() {
        let mut s = State::default();
        s.received(0, b"abcd").unwrap();
        s.received(2, b"cdef").unwrap();
        s.received(0, b"ab").unwrap();
        assert_eq!(s.inbox, *b"abcdef");
        assert_eq!(s.got, 6);
        assert!(s.received(7, b"h").is_err(), "a gap");
        assert!(s.received(6, &vec![0; WINDOW]).is_err(), "too much");
        assert!(s.received(u64::MAX, b"x").is_err());
        assert!(s.ends_at(5).is_err() && s.ends_at(7).is_err());
        s.ends_at(6).unwrap();
        s.ends_at(6).unwrap();
        assert!(s.in_ended && s.got == 7);
        assert!(s.received(6, b"gh").is_err(), "after the end");
    }
    #[test]
    fn only_bytes_really_sent_can_be_confirmed() {
        let mut s = State::default();
        s.out.extend(b"abcd");
        s.acked(3).unwrap();
        s.acked(1).unwrap(); // late, from an old link
        assert_eq!((s.base, s.out.len()), (3, 1));
        assert!(s.acked(5).is_err());
        s.out_ended = true;
        s.acked(5).unwrap();
        assert!(s.end_used && s.out.is_empty());
        s.lanes.insert(1, Lane::new());
        assert!(s.got_on(1, 1).is_err());
    }
    #[test]
    fn pieces_out_of_order_are_put_back() {
        let mut s = State {
            accepts_wide: true,
            ..State::default()
        };
        s.received(4, b"ef").unwrap();
        s.received(2, b"cde").unwrap();
        s.ends_at(8).unwrap();
        assert!(s.inbox.is_empty() && !s.in_ended);
        assert!(s.received(7, b"hi").is_err(), "past the end");
        s.received(0, b"ab").unwrap();
        assert_eq!((s.inbox == *b"abcdef", s.got), (true, 6));
        s.received(6, b"gh").unwrap();
        assert!(s.in_ended && s.early_bytes == 0 && s.early.is_empty());
        assert_eq!(s.inbox, *b"abcdefgh");
    }
    #[test]
    fn an_old_resume_point_is_only_late_news() {
        for wide in [false, true] {
            let mut s = State {
                wide,
                ..State::default()
            };
            s.out.extend(b"abcdef");
            s.lanes.insert(1, Lane::new());
            // they confirmed 4 bytes, so they have them, even if the point says 3
            s.acked(4).unwrap();
            assert!(s.can_resume_from(3) && s.can_resume_from(4) && s.can_resume_from(6));
            s.arrived_until(3);
            assert_eq!((s.base, s.next), (4, 4));
            assert_eq!(s.take(1), Some((4, 2)), "nothing twice, nothing skipped");
            assert!(!s.can_resume_from(7), "never sent");
        }
    }
    #[test]
    fn early_bytes_have_a_limit() {
        let mut s = State {
            accepts_wide: true,
            ..State::default()
        };
        assert!(s.received(WIDE_WINDOW as u64, b"x").is_err());
        // overlapping pieces would make us keep the same bytes many times
        let b = vec![0; CHUNK];
        let r = (1..5000u64).try_for_each(|at| s.received(at, &b));
        assert!(r.is_err() && s.early_bytes <= 2 * WIDE_WINDOW + CHUNK + PIECE_COST);
        for size in [0, 1] {
            let mut s = State {
                accepts_wide: true,
                ..State::default()
            };
            let r = (1..WIDE_WINDOW as u64).try_for_each(|at| s.received(at, &vec![0; size]));
            assert_eq!(r.is_ok(), size == 0);
            assert!(s.early.len() <= 2 * WIDE_WINDOW / PIECE_COST + 1);
        }
    }
    #[test]
    fn what_a_dead_lane_carried_is_sent_again() {
        let mut s = State {
            wide: true,
            ..State::default()
        };
        s.out.extend(vec![0; 3 * CHUNK]);
        s.lanes.insert(1, Lane::new());
        s.lanes.insert(2, Lane::new());
        let c = CHUNK as u64;
        assert_eq!(s.take(1), Some((0, c)));
        assert_eq!(s.take(2), Some((c, c)));
        assert_eq!(s.take(1), Some((2 * c, c)));
        assert_eq!(s.take(2), None, "too soon to repeat");
        s.got_on(1, c).unwrap(); // the first one arrived, the third did not
        s.lane_gone(1);
        assert_eq!(s.take(2), Some((2 * c, c)));
        assert_eq!(s.take(2), None);
        // a late piece is repeated by a free lane, once
        s.lanes.insert(3, Lane::new());
        std::thread::sleep(LATE + Duration::from_millis(20));
        assert_eq!(s.take(3), Some((c, c)));
        s.acked(3 * c).unwrap();
        assert!(s.flying.is_empty() && s.lanes[&2].pieces.is_empty());
        assert_eq!(s.take(3), None);
        s.out_ended = true;
        assert_eq!(s.take(3), Some((3 * c, 1)));
        s.lane_gone(3);
        assert_eq!(s.take(2), Some((3 * c, 1)), "the end too");
    }
}
