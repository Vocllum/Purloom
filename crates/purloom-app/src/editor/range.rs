use purloom_core::{ClipId, Command, History, Project, Tick, TrackId};

use super::edits::{split_commands, warped_clip_end, TAKE_SPLIT_HINT};
use super::{Applied, Editor};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RangeEdit {
    Split,
    Delete,
    Duplicate,
}

pub(crate) struct RangePlan {
    pub preview: Project,
    pub commands: Vec<Command>,
    pub selected: Vec<ClipId>,
    split_rate: Option<u32>,
}

impl RangePlan {
    fn push(&mut self, command: Command) -> Result<(), String> {
        self.preview
            .apply(command.clone())
            .map_err(|e| e.to_string())?;
        self.commands.push(command);
        Ok(())
    }

    fn create(&mut self, command: Command) -> Result<ClipId, String> {
        let first = ClipId(self.preview.next_id());
        self.push(command)?;
        self.preview
            .clips()
            .range(first..)
            .next()
            .map(|(&id, _)| id)
            .or_else(|| {
                self.preview
                    .note_clips()
                    .range(first..)
                    .next()
                    .map(|(&id, _)| id)
            })
            .ok_or_else(|| "未生成区间片段".to_owned())
    }

    fn split(
        &mut self,
        id: ClipId,
        at: Tick,
        copy_source: Option<ClipId>,
    ) -> Result<ClipId, String> {
        let command = if let Some(clip) = self.preview.clips().get(&id) {
            Command::Batch(
                split_commands(&self.preview, clip, at, self.split_rate, copy_source)?
                    .ok_or("区间边界无法映射到有效的音频帧")?,
            )
        } else {
            Command::SplitNoteClip { id, at }
        };
        self.create(command)
    }

    fn remove(&mut self, id: ClipId) -> Result<(), String> {
        self.push(if self.preview.clips().contains_key(&id) {
            Command::RemoveClip { id }
        } else {
            Command::RemoveNoteClip { id }
        })
    }

    fn edit(
        &mut self,
        mut id: ClipId,
        track: TrackId,
        lo: Tick,
        hi: Tick,
        edit: RangeEdit,
    ) -> Result<(), String> {
        let audio = self.preview.clips().get(&id);
        let (owner, start, end) = if let Some(c) = audio {
            (
                c.track,
                c.start,
                warped_clip_end(&self.preview, c).ok_or("无法确定音频长度")?,
            )
        } else {
            let c = self.preview.note_clip(id).ok_or("片段已不存在")?;
            (c.track, c.start, Tick(c.start.0 + c.length.0))
        };
        if owner != track || start >= hi || end <= lo {
            return Ok(());
        }
        let copy = edit == RangeEdit::Duplicate;
        let copy_source = copy.then_some(id);
        if (copy || start < lo || hi < end) && self.preview.clip_referenced_by_take_lane(id) {
            return Err(TAKE_SPLIT_HINT.to_owned());
        }
        if copy {
            id = self.create(if audio.is_some() {
                Command::DuplicateAudioClip { id, track, start }
            } else {
                Command::DuplicateNoteClip { id, track, start }
            })?;
        }
        if end > hi {
            let right = self.split(id, hi, copy_source)?;
            if copy {
                self.remove(right)?;
            }
        }
        if start < lo {
            let left = id;
            id = self.split(left, lo, copy_source)?;
            if copy {
                self.remove(left)?;
            }
        }
        if edit == RangeEdit::Delete {
            return self.remove(id);
        }
        if copy {
            let start = Tick(start.max(lo).0 + (hi.0 - lo.0));
            self.push(if self.preview.clips().contains_key(&id) {
                Command::MoveClip { id, track, start }
            } else {
                Command::MoveNoteClipTo { id, track, start }
            })?;
        }
        self.selected.push(id);
        Ok(())
    }
}

impl Editor {
    pub(crate) fn edit_range(
        &mut self,
        project: &mut Project,
        history: &mut History,
        track: TrackId,
        lo: Tick,
        hi: Tick,
        edit: RangeEdit,
    ) -> Applied {
        let plan = match RangePlan::build(
            self.selection
                .clips
                .iter()
                .chain(&self.selection.note_clips)
                .copied(),
            project,
            track,
            lo,
            hi,
            edit,
            self.split_rate,
        ) {
            Ok(plan) => plan,
            Err(err) => return Applied::failed(&err),
        };
        let applied = self.run(project, history, plan.commands);
        if applied.changed {
            self.select_clips_preserving_play_start(project, &plan.selected);
        }
        applied
    }
}

impl RangePlan {
    pub(crate) fn build(
        ids: impl IntoIterator<Item = ClipId>,
        project: &Project,
        track: TrackId,
        lo: Tick,
        hi: Tick,
        edit: RangeEdit,
        split_rate: Option<u32>,
    ) -> Result<RangePlan, String> {
        if lo.0 < 0 || hi <= lo || hi.0 > purloom_core::MAX_TIME {
            return Err("所选区间超出工程时间范围".into());
        }
        let mut plan = RangePlan {
            preview: project.snapshot(),
            commands: Vec::new(),
            selected: Vec::new(),
            split_rate,
        };
        for id in ids {
            plan.edit(id, track, lo, hi, edit)?;
        }
        Ok(plan)
    }
}
