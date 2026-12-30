use super::*;
struct Tree<'a> {
    tag: &'a str,
    attrs: BTreeMap<&'a str, &'a [u8]>,
    children: Vec<Tree<'a>>,
}
fn take<'a>(data: &mut &'a [u8], size: usize) -> Result<&'a [u8]> {
    let (bytes, rest) = data
        .split_at_checked(size)
        .context("Truncated VoiSona data")?;
    *data = rest;
    Ok(bytes)
}
fn count(data: &mut &[u8]) -> Result<usize> {
    let n = take(data, 1)?[0] as usize;
    ensure!(n <= 4, "Invalid VoiSona length");
    Ok(take(data, n)?
        .iter()
        .rev()
        .fold(0, |v, b| v * 256 + *b as usize))
}
fn string<'a>(data: &mut &'a [u8]) -> Result<&'a str> {
    let len = data
        .iter()
        .position(|&b| b == 0)
        .context("Missing string terminator")?;
    Ok(std::str::from_utf8(&take(data, len + 1)?[..len])?)
}
impl<'a> Tree<'a> {
    fn parse(data: &mut &'a [u8], depth: usize) -> Result<Self> {
        ensure!(depth < 64, "VoiSona tree too deep");
        let tag = string(data)?;
        let mut attrs = BTreeMap::new();
        let mut children = vec![];
        for _ in 0..count(data)? {
            let k = string(data)?;
            let len = count(data)?;
            attrs.insert(k, take(data, len)?);
        }
        for _ in 0..count(data)? {
            children.push(Tree::parse(data, depth + 1)?)
        }
        Ok(Self {
            tag,
            attrs,
            children,
        })
    }
    fn child(&self, key: &str) -> Result<&Self> {
        self.children
            .iter()
            .find(|c| c.tag == key)
            .with_context(|| format!("Missing {key}"))
    }
    fn value(&self, k: &str) -> Result<&'a [u8]> {
        self.attrs
            .get(k)
            .copied()
            .and_then(|v| v.get(1..))
            .with_context(|| format!("Missing {k}"))
    }
    fn int(&self, k: &str) -> Result<i64> {
        Ok(i32::from_le_bytes(self.value(k)?.try_into()?).into())
    }
    fn text(&self, k: &str) -> Result<&str> {
        Ok(std::str::from_utf8(self.value(k)?)?.trim_end_matches('\0'))
    }
}
pub(super) fn read(mut bytes: &[u8]) -> Result<Score> {
    let root = Tree::parse(&mut bytes, 0)?;
    ensure!(root.tag == "TSSolution", "Expected TSSolution");
    let mut s = Score::default();
    for track in &root.child("Tracks")?.children {
        if track.int("Type")? != 0 {
            continue;
        }
        let mut data = track.value("PluginData")?;
        if data.starts_with(b"VST") {
            take(&mut data, 48)?;
        }
        let state = Tree::parse(&mut data, 0)?;
        let song = state.child("Song")?;
        if s.tracks.is_empty() {
            for t in &song.child("Tempo")?.children {
                s.tempo(
                    t.int("Clock")? / 2,
                    f64::from_le_bytes(t.value("Tempo")?.try_into()?),
                )?
            }
            let mut prev = 0;
            let mut bar = 0;
            for m in &song.child("Beat")?.children {
                let tick = m.int("Clock")? / 2;
                bar += (tick - prev) / s.bar_length(i32::MAX);
                s.meter(bar, m.int("Beats")?, m.int("BeatType")?)?;
                prev = tick;
            }
        }
        let mut lane = Lane {
            name: track.text("Name")?.into(),
            ..Default::default()
        };
        for n in song
            .child("Score")?
            .children
            .iter()
            .filter(|n| n.tag == "Note")
        {
            lane.notes.push(note(
                n.int("Clock")? / 2,
                n.int("Duration")? / 2,
                n.int("PitchStep")? + 12 * (n.int("PitchOctave")? + 1),
                n.text("Lyric")?,
                Some(n.text("Phoneme").unwrap_or("")),
            )?)
        }
        s.tracks.push(lane)
    }
    Ok(s)
}
struct Writer(Vec<u8>);
impl Writer {
    fn count(&mut self, n: usize) -> Result<()> {
        let n = u32::try_from(n)?;
        let size = (32 - n.leading_zeros()).div_ceil(8);
        self.0.push(size as u8);
        self.0.extend(&n.to_le_bytes()[..size as usize]);
        Ok(())
    }
    fn string(&mut self, v: &str) {
        self.0.extend(v.replace('\0', "").bytes());
        self.0.push(0)
    }
    fn node(&mut self, tag: &str, props: usize) -> Result<()> {
        self.string(tag);
        self.count(props)
    }
    fn prop(&mut self, k: &str, tag: u8, data: &[u8]) -> Result<()> {
        self.string(k);
        self.count(data.len() + 1)?;
        self.0.push(tag);
        self.0.extend(data);
        Ok(())
    }
    fn int(&mut self, k: &str, n: i64) -> Result<()> {
        self.prop(k, 1, &i32::try_from(n)?.to_le_bytes())
    }
    fn text(&mut self, k: &str, v: &str) -> Result<()> {
        let mut bytes = v.as_bytes().to_vec();
        bytes.push(0);
        self.prop(k, 5, &bytes)
    }
    fn group(&mut self, k: &str, n: usize) -> Result<()> {
        self.node(k, 0)?;
        self.count(n)
    }
}
pub(super) fn write(s: &Score) -> Result<Vec<u8>> {
    let mut out = Writer(include_bytes!("../tssln-header.bin").to_vec());
    out.count(s.tracks.len())?;
    for lane in &s.tracks {
        out.node("Track", 6)?;
        out.int("Type", 0)?;
        out.text("Name", &lane.name)?;
        out.int("State", 0)?;
        out.prop("Volume", 4, &0f64.to_le_bytes())?;
        out.prop("Pan", 4, &0f64.to_le_bytes())?;
        let mut state = Writer(include_bytes!("../tssln-state.bin").to_vec());
        state.group("Song", 3)?;
        state.group("Tempo", s.tempos.len())?;
        for t in &s.tempos {
            state.node("Sound", 2)?;
            state.int("Clock", t.tick_position * 2)?;
            state.prop("Tempo", 4, &t.bpm.to_le_bytes())?;
            state.count(0)?
        }
        state.group("Beat", s.time_signatures.len())?;
        for m in &s.time_signatures {
            state.node("Time", 3)?;
            state.int("Clock", s.bar_tick(m.measure_position) * 2)?;
            state.int("Beats", m.numerator.into())?;
            state.int("BeatType", m.denominator.into())?;
            state.count(0)?
        }
        state.group("Score", lane.notes.len() + 2)?;
        state.node("Key", 3)?;
        state.int("Clock", 0)?;
        state.int("Fifths", 0)?;
        state.int("Mode", 0)?;
        state.count(0)?;
        state.node("Dynamics", 2)?;
        state.int("Clock", 0)?;
        state.int("Value", 5)?;
        state.count(0)?;
        for n in &lane.notes {
            state.node("Note", 7)?;
            state.int("PitchStep", (n.key % 12).into())?;
            state.int("PitchOctave", (n.key / 12 - 1).into())?;
            state.text("Lyric", &n.lyric)?;
            state.text("Phoneme", n.phoneme.as_deref().unwrap_or(""))?;
            state.int("Clock", n.tick_on * 2)?;
            state.int("Syllabic", 0)?;
            state.int("Duration", (n.tick_off - n.tick_on) * 2)?;
            state.count(0)?
        }
        state.node("Parameter", 1)?;
        state.prop("VocoderLogF0", 4, &0f64.to_le_bytes())?;
        state.count(0)?;
        state.group("SignerConfig", 0)?;
        out.prop("PluginData", 8, &state.0)?;
        out.count(0)?;
    }
    out.0.extend(include_bytes!("../tssln-gui.bin"));
    Ok(out.0)
}
