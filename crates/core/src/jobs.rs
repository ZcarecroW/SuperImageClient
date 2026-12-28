//! Jobs: one request to the API and everything that follows it (polling, downloading, filing).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cost::{Cost, Estimate};
use crate::draft::ImageRef;
use crate::ids::{ImageId, JobId, RemoteId};
use crate::library::{GridRef, MediaKind};
use crate::request::{ClassicRequest, GemRequest, ToolKind, ToolRequest};

/// What a job asks the API for. Input images are references, resolved when the job is sent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum JobRequest {
    /// `POST /generate`. `img2img` / `controlnet` images are resolved from the refs.
    Classic {
        request: ClassicRequest,
        #[serde(default)]
        img2img: Option<ImageRef>,
        #[serde(default)]
        controlnet: Option<ImageRef>,
    },
    /// `POST /generate/gem`. Image fields in `request.form_values` hold serialized `ImageRef`s.
    Gem {
        request: GemRequest,
        #[serde(default)]
        video: bool,
    },
    /// `POST /tools/…`. `image` / `second_image` in `request` are filled from the refs.
    Tool {
        request: ToolRequest,
        image: ImageRef,
        #[serde(default)]
        second_image: Option<ImageRef>,
    },
}

impl JobRequest {
    pub fn tool(&self) -> Option<ToolKind> {
        match self {
            JobRequest::Tool { request, .. } => Some(request.tool),
            _ => None,
        }
    }

    pub fn is_video(&self) -> bool {
        matches!(self, JobRequest::Gem { video: true, .. })
    }

    /// The kind of library entry this job produces.
    pub fn media_kind(&self) -> MediaKind {
        match self {
            JobRequest::Classic { .. } => MediaKind::Generated,
            JobRequest::Gem { video: true, .. } => MediaKind::Video,
            JobRequest::Gem { .. } => MediaKind::Generated,
            JobRequest::Tool { request, .. } => match request.tool {
                ToolKind::Upscale => MediaKind::Upscaled,
                ToolKind::RemoveBackground => MediaKind::BackgroundRemoved,
                ToolKind::FaceSwap => MediaKind::FaceSwapped,
                ToolKind::Instruct => MediaKind::Edited,
                ToolKind::FluxImg2Img => MediaKind::Reimagined,
                ToolKind::ImageToPrompt => MediaKind::Imported,
            },
        }
    }

    /// The spend kind recorded for statistics.
    pub fn spend_kind(&self) -> String {
        match self {
            JobRequest::Classic { .. } => "generate".into(),
            JobRequest::Gem { video: true, .. } => "video".into(),
            JobRequest::Gem { .. } => "gem".into(),
            JobRequest::Tool { request, .. } => {
                serde_json::to_value(request.tool).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
            }
        }
    }
}

/// Where a job is in its life.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum JobState {
    /// Waiting its turn (and for the write budget).
    #[default]
    Queued,
    /// Held back: the queue is paused or a budget is reached.
    Held {
        reason: String,
    },
    /// The request is being sent.
    Submitting,
    /// Accepted; polling the batch.
    Running {
        batch_id: RemoteId,
        /// Unix milliseconds when the API accepted it.
        since: i64,
    },
    /// Results are being downloaded into the library.
    Downloading {
        batch_id: RemoteId,
    },
    Done {
        images: Vec<ImageId>,
        /// Text answers (image to prompt).
        #[serde(default)]
        text: Option<String>,
    },
    Failed {
        error: String,
    },
    Cancelled,
}

impl JobState {
    pub fn is_finished(&self) -> bool {
        matches!(self, JobState::Done { .. } | JobState::Failed { .. } | JobState::Cancelled)
    }

    /// Finished, or on hold until the user lets it go on: waiting longer brings nothing.
    pub fn is_settled(&self) -> bool {
        self.is_finished() || matches!(self, JobState::Held { .. })
    }

    pub fn is_active(&self) -> bool {
        matches!(self, JobState::Submitting | JobState::Running { .. } | JobState::Downloading { .. })
    }

    pub fn label(&self) -> &'static str {
        match self {
            JobState::Queued => "Queued",
            JobState::Held { .. } => "On hold",
            JobState::Submitting => "Sending",
            JobState::Running { .. } => "Generating",
            JobState::Downloading { .. } => "Downloading",
            JobState::Done { .. } => "Done",
            JobState::Failed { .. } => "Failed",
            JobState::Cancelled => "Cancelled",
        }
    }
}

/// When a job was accepted and finished, and what it was charged (the Queue's details, the
/// CLI and MCP show them). Filled in by [`Job::enter`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct JobTiming {
    /// Unix milliseconds when Supermachine accepted the job.
    pub started_at: Option<i64>,
    /// Unix milliseconds when it ended (done, failed or cancelled).
    pub finished_at: Option<i64>,
    /// What Supermachine took when it accepted the job: its own figure where the answer names
    /// one (tools), else the price-list estimate. `None` while nothing was charged.
    pub charged: Option<Cost>,
    /// The spending record of that in the library, to book a refund back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spend: Option<i64>,
    /// What failed results had cost was booked back (once, however often the job is checked).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub refunded: bool,
}

impl JobTiming {
    /// Milliseconds between being queued (`created_at`) and being accepted.
    pub fn waited_ms(&self, created_at: i64) -> Option<i64> {
        self.started_at.map(|started| (started - created_at).max(0))
    }

    /// Milliseconds the job took from being accepted to its end (to `now` while it runs).
    pub fn took_ms(&self, now: i64) -> Option<i64> {
        self.started_at.map(|started| (self.finished_at.unwrap_or(now) - started).max(0))
    }
}

/// One job in the queue.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: JobId,
    /// Short text for the queue list ("Supermachine General · a fox in snow").
    pub label: String,
    pub request: JobRequest,
    pub state: JobState,
    pub estimate: Estimate,
    /// Images this job should produce.
    pub expected: u32,
    /// Unix milliseconds.
    pub created_at: i64,
    /// Jobs started together (a batch, a grid, a showcase) share a group.
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub grid: Option<GridRef>,
    /// The library image this job works on or varies (lineage).
    #[serde(default)]
    pub parent: Option<ImageId>,
    /// The model's id and title, for the library and statistics.
    #[serde(default)]
    pub model_id: Option<RemoteId>,
    #[serde(default)]
    pub model_title: String,
    /// Extra parameters to store with the results (the form, the prompt as typed …).
    #[serde(default)]
    pub params: Value,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default)]
    pub profile_id: String,
    /// When it was accepted and finished, and what it was charged.
    #[serde(default)]
    pub timing: JobTiming,
}

impl Job {
    /// Whether the job may still be cancelled.
    pub fn cancellable(&self) -> bool {
        !self.state.is_finished()
    }

    /// Moves the job to `state` at `now` (Unix ms), noting when it was accepted and when it
    /// ended. Being accepted again (a restored job polled anew) keeps the first time.
    pub fn enter(&mut self, state: JobState, now: i64) {
        if matches!(state, JobState::Running { .. }) && self.timing.started_at.is_none() {
            self.timing.started_at = Some(now);
        }
        if state.is_finished() && !self.state.is_finished() {
            self.timing.finished_at = Some(now);
        }
        self.state = state;
    }

    /// The job as it is queued again (retry, run again): waiting, with no history.
    pub fn fresh(&self, now: i64) -> Job {
        Job { state: JobState::Queued, attempts: 0, created_at: now, timing: JobTiming::default(), ..self.clone() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_survives_a_round_trip_through_json() {
        let job = Job {
            id: JobId(7),
            label: "x".into(),
            request: JobRequest::Tool {
                request: ToolRequest {
                    tool: ToolKind::Upscale,
                    image: String::new(),
                    second_image: None,
                    settings: Default::default(),
                    folder_id: None,
                },
                image: ImageRef::Library(ImageId(3)),
                second_image: None,
            },
            state: JobState::Running { batch_id: "b".into(), since: 5 },
            estimate: Estimate::default(),
            expected: 1,
            created_at: 1,
            group: None,
            grid: None,
            parent: Some(ImageId(3)),
            model_id: None,
            model_title: String::new(),
            params: Value::Null,
            attempts: 0,
            profile_id: "p".into(),
            timing: JobTiming { started_at: Some(5), finished_at: None, charged: Some(Cost::credits(2.0)), ..JobTiming::default() },
        };
        let text = serde_json::to_string(&job).unwrap();
        assert_eq!(serde_json::from_str::<Job>(&text).unwrap(), job);
        assert_eq!(job.request.media_kind(), MediaKind::Upscaled);
        assert_eq!(job.request.spend_kind(), "upscale");
    }

    #[test]
    fn a_job_saved_before_timing_existed_still_loads() {
        let text = r#"{"id":3,"label":"x","request":{"type":"tool","request":{"tool":"upscale","image":""},"image":{"from":"library","value":1}},
                      "state":{"state":"queued"},"estimate":{},"expected":1,"createdAt":1}"#;
        let job: Job = serde_json::from_str(text).unwrap();
        assert_eq!(job.timing, JobTiming::default());
    }

    #[test]
    fn entering_states_records_when_it_started_and_ended() {
        let mut job: Job = serde_json::from_str(
            r#"{"id":1,"label":"x","request":{"type":"tool","request":{"tool":"upscale","image":""},"image":{"from":"library","value":1}},
                "state":{"state":"queued"},"estimate":{},"expected":1,"createdAt":100}"#,
        )
        .unwrap();
        job.enter(JobState::Submitting, 150);
        assert_eq!(job.timing.started_at, None, "sending is not being accepted");
        job.enter(JobState::Running { batch_id: "b".into(), since: 200 }, 200);
        job.enter(JobState::Running { batch_id: "b".into(), since: 900 }, 900);
        assert_eq!(job.timing.started_at, Some(200), "a second acceptance keeps the first time");
        assert_eq!(job.timing.waited_ms(job.created_at), Some(100));
        assert_eq!(job.timing.took_ms(1200), Some(1000), "a running job counts to now");
        job.enter(JobState::Done { images: Vec::new(), text: None }, 1500);
        job.enter(JobState::Cancelled, 1700);
        assert_eq!(job.timing.finished_at, Some(1500), "the first end counts");
        assert_eq!(job.timing.took_ms(9999), Some(1300));
        let again = job.fresh(2000);
        assert_eq!((again.state, again.timing, again.created_at), (JobState::Queued, JobTiming::default(), 2000));
    }
}
