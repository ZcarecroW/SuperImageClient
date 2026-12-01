//! Jobs: one request to the API and everything that follows it (polling, downloading, filing).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cost::Estimate;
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
}

impl Job {
    /// Whether the job may still be cancelled.
    pub fn cancellable(&self) -> bool {
        !self.state.is_finished()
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
        };
        let text = serde_json::to_string(&job).unwrap();
        assert_eq!(serde_json::from_str::<Job>(&text).unwrap(), job);
        assert_eq!(job.request.media_kind(), MediaKind::Upscaled);
        assert_eq!(job.request.spend_kind(), "upscale");
    }
}
