use super::*;
struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let (part, rest) = self.0.split_at_checked(len).context("Truncated DV data")?;
        self.0 = rest;
        Ok(part)
    }
    fn int(&mut self) -> Result<i64> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into()?).into())
    }
    fn block(&mut self) -> Result<Reader<'a>> {
        let len = self.int()?.try_into()?;
        Ok(Reader(self.take(len)?))
    }
    fn text(&mut self) -> Result<String> {
        let bytes = self.block()?.0;
        Ok(std::str::from_utf8(bytes)
            .map(str::to_owned)
            .unwrap_or_else(|_| encoding_rs::GBK.decode(bytes).0.into_owned()))
    }
}
pub(super) fn read(bytes: &[u8]) -> Result<Score> {
    let mut input = Reader(bytes);
    ensure!(input.take(8)? == b"SHARPKEY", "Invalid DV header");
    input.take(40)?;
    let mut s = Score::default();
    for _ in 0..input.int()? {
        s.tempo(input.int()?, input.int()? as f64 / 100.)?
    }
    let mut meters = input.block()?;
    for _ in 0..meters.int()? {
        s.meter(meters.int()? + 3, meters.int()?, meters.int()?)?
    }
    let offset = s.bar_tick(4);
    for m in &mut s.time_signatures {
        m.measure_position = (m.measure_position - 4).max(0)
    }
    for t in &mut s.tempos {
        t.tick_position = (t.tick_position - offset).max(0)
    }
    for _ in 0..input.int()? {
        let kind = input.int()?;
        let mut lane = Lane {
            name: input.text()?,
            ..Default::default()
        };
        input.take(10)?;
        if kind != 0 {
            input.take(4)?;
            for _ in 0..input.int()? {
                input.take(8)?;
                input.block()?;
                input.block()?;
            }
            continue;
        }
        let mut segments = input.block()?;
        let mut curve = BTreeMap::new();
        for _ in 0..segments.int()? {
            let start = segments.int()? - offset;
            segments.int()?;
            segments.block()?;
            segments.block()?;
            let mut notes = segments.block()?;
            for _ in 0..notes.int()? {
                let pos = notes.int()?;
                let duration = notes.int()?;
                let key = 115 - notes.int()?;
                notes.int()?;
                let lyric = notes.text()?;
                notes.block()?;
                notes.take(1)?;
                notes.block()?;
                notes.block()?;
                notes.take(38)?;
                notes.block()?;
                notes.int()?;
                lane.notes
                    .push(note(start + pos, duration, key, &lyric, None)?)
            }
            segments.block()?;
            let mut pitch = segments.block()?;
            for _ in 0..pitch.int()? {
                let t = pitch.int()?;
                let v = pitch.int()?;
                if t >= 0 && v >= 0 {
                    curve.insert(start + t, 115.5 - v as f64 / 100.);
                }
            }
            for _ in 0..5 {
                segments.block()?;
            }
        }
        lane.set_pitch(curve, true);
        s.tracks.push(lane);
    }
    Ok(s)
}
#[derive(Default)]
struct Writer(Vec<u8>);
impl Writer {
    fn put(&mut self, v: i64) -> Result<()> {
        self.0.extend(i32::try_from(v)?.to_le_bytes());
        Ok(())
    }
    fn block(&mut self, b: &[u8]) -> Result<()> {
        self.put(b.len() as i64)?;
        self.0.extend(b);
        Ok(())
    }
    fn text(&mut self, s: &str) -> Result<()> {
        self.block(s.as_bytes())
    }
    fn points(&mut self, pairs: &[(i64, i64)]) -> Result<()> {
        self.put((4 + 8 * pairs.len()) as i64)?;
        self.put(pairs.len() as i64)?;
        for &(x, y) in pairs {
            self.put(x)?;
            self.put(y)?
        }
        Ok(())
    }
}
pub(super) fn write(s: &Score) -> Result<Vec<u8>> {
    let offset = s.bar_length(0) * 4;
    let mut out = Writer(b"ext1ext2ext3ext4ext5ext6ext7".to_vec());
    out.points(
        &s.tempos
            .iter()
            .map(|t| {
                (
                    if t.tick_position == 0 {
                        0
                    } else {
                        t.tick_position + offset
                    },
                    (t.bpm * 100.).round() as i64,
                )
            })
            .collect::<Vec<_>>(),
    )?;
    out.put((4 + 12 * s.time_signatures.len()) as i64)?;
    out.put(s.time_signatures.len() as i64)?;
    for m in &s.time_signatures {
        out.put(if m.measure_position == 0 {
            -3
        } else {
            i64::from(m.measure_position) + 1
        })?;
        out.put(m.numerator.into())?;
        out.put(m.denominator.into())?
    }
    out.put(s.tracks.len() as i64)?;
    for lane in &s.tracks {
        out.put(0)?;
        out.text(&lane.name)?;
        out.0.extend([0, 0]);
        out.put(30)?;
        out.put(0)?;
        let mut seg = Writer::default();
        seg.put(1)?;
        seg.put(offset)?;
        seg.put(lane.end().max(1920))?;
        seg.text(&lane.name)?;
        seg.text("")?;
        let mut notes = Writer::default();
        notes.put(lane.notes.len() as i64)?;
        for n in &lane.notes {
            for value in [n.tick_on, n.tick_off - n.tick_on, 115 - i64::from(n.key), 0] {
                notes.put(value)?
            }
            notes.text(&n.lyric)?;
            notes.text(&n.lyric)?;
            notes.0.push(0);
            let mut envelopes = Writer::default();
            for _ in 0..2 {
                envelopes.points(&[(-1, 0), (100001, 0)])?
            }
            envelopes.points(&[(0, 0), (1124, 0)])?;
            notes.block(&envelopes.0)?;
            // DV stores a fixed 1024-sample oscillator table and four gain controls per note.
            let vibrato = include_bytes!("dv-vibrato.bin");
            notes.block(&vibrato[..4100])?;
            notes.0.extend(&vibrato[4100..]);
            for value in [0, 0, 0, 0, -1, 0, -1] {
                notes.put(value)?
            }
        }
        seg.block(&notes.0)?;
        let flat = [(-1, 128), (307201, 128)];
        seg.points(&flat)?;
        let mut pitch = vec![(-1, -1)];
        for (tick, v) in lane.curve(true) {
            if pitch.len() == 1 {
                pitch.push((tick, -1))
            }
            pitch.push((tick, ((115.5 - v) * 100.).round() as i64));
        }
        seg.points(&pitch)?;
        for _ in 0..4 {
            seg.points(&flat)?
        }
        seg.points(&[(-1, 0), (307201, 0)])?;
        out.block(&seg.0)?;
    }
    let mut header = Writer(b"SHARPKEY".to_vec());
    header.put(5)?;
    header.block(&out.0)?;
    Ok(header.0)
}
