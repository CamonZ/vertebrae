//! The scorer's socket protocol, version [`VERSION`].
//!
//! Every frame is a big-endian `u32` byte length followed by that many bytes
//! of JSON, at most [`MAX_FRAME_BYTES`]: `{"version": 1, "body": …}`. A
//! client sends [`Request`]s and reads [`Response`]s. A job crosses whole: its
//! passes (prompt and head names) and its gate, so [`Job::key`] and what the
//! model reads are the same on both sides.
//!
//! Requests are commands, decoded strictly: an unknown field, type, head, or
//! version is refused before anything is queued. A missing `gate` means no
//! gate, as `null` does.

use crate::head::Head;
use crate::route::{Job, Pass};
use crate::{pinned, Outcome};
use serde::{de::Error as _, Deserialize, Deserializer, Serialize, Serializer};
use std::{collections::BTreeSet, fmt, io};
use tokio::io::{AsyncRead, AsyncReadExt};

pub const VERSION: u32 = 1;
pub const MAX_FRAME_BYTES: u32 = 32 * 1024 * 1024;
pub const MAX_UNITS: usize = 256;

/// Whom a job serves: a person waiting (the GUI) or a workflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Interactive,
    Background,
}

/// The caller's name for a job, unique among its unfinished jobs on the
/// connection.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct JobName(String);

/// A pinned model's version; a scorer scores only for its own.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ModelVersion(String);

macro_rules! text {
    ($name:ident) => {
        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl From<&str> for $name {
            fn from(text: &str) -> Self {
                Self(text.to_owned())
            }
        }

        impl From<String> for $name {
            fn from(text: String) -> Self {
                Self(text)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

text!(JobName);
text!(ModelVersion);

impl ModelVersion {
    pub fn pinned() -> Self {
        Self(pinned::version().to_owned())
    }
}

/// The units of one submit: at least one and at most [`MAX_UNITS`].
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Units(Vec<Job>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitsError {
    Empty,
    TooMany(usize),
}

impl UnitsError {
    pub fn rejection(self, job: JobName) -> Rejection {
        match self {
            Self::Empty => Rejection::Malformed {
                job: Some(job),
                reason: "a submit needs units".into(),
            },
            Self::TooMany(units) => Rejection::TooManyUnits {
                job,
                units,
                limit: MAX_UNITS,
            },
        }
    }
}

impl Units {
    pub fn new(units: Vec<Job>) -> Result<Self, UnitsError> {
        match units.len() {
            0 => Err(UnitsError::Empty),
            n if n > MAX_UNITS => Err(UnitsError::TooMany(n)),
            _ => Ok(Self(units)),
        }
    }

    pub fn one(unit: Job) -> Self {
        Self(vec![unit])
    }

    pub fn as_slice(&self) -> &[Job] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<Job> {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    /// Score `units`; each answers with one [`Response::Result`] carrying
    /// its index. `model` must be the scorer's pinned model.
    Submit {
        job: JobName,
        priority: Priority,
        model: ModelVersion,
        units: Units,
    },
    /// Stop `job`: once [`Response::Cancelled`] arrives, none of its units
    /// starts or answers. Cancelling a finished or unknown job is answered
    /// alike.
    Cancel { job: JobName },
}

/// [`Request`] as read, before its units are checked.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum RequestIn {
    Submit {
        job: JobName,
        priority: Priority,
        model: ModelVersion,
        units: Vec<Job>,
    },
    Cancel {
        job: JobName,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Response {
    Result {
        job: JobName,
        unit: usize,
        outcome: Outcome,
    },
    Cancelled {
        job: JobName,
    },
    Error(Rejection),
}

/// Why a request was refused; nothing of it was queued.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "error", rename_all = "snake_case", deny_unknown_fields)]
pub enum Rejection {
    UnsupportedVersion {
        found: u32,
        supported: u32,
    },
    /// Not a request this version defines; `job` when it named one.
    Malformed {
        job: Option<JobName>,
        reason: String,
    },
    TooManyUnits {
        job: JobName,
        units: usize,
        limit: usize,
    },
    /// The frame announced more bytes than [`MAX_FRAME_BYTES`]; the scorer
    /// closes the connection after saying so.
    FrameTooLarge {
        bytes: u32,
        limit: u32,
    },
    QueueFull {
        job: JobName,
        capacity: usize,
    },
    DuplicateJob {
        job: JobName,
    },
    ModelMismatch {
        job: JobName,
        expected: ModelVersion,
        actual: ModelVersion,
    },
}

impl Rejection {
    /// The refused job, when the request named one the scorer could read.
    pub fn job(&self) -> Option<&JobName> {
        match self {
            Self::UnsupportedVersion { .. } | Self::FrameTooLarge { .. } => None,
            Self::Malformed { job, .. } => job.as_ref(),
            Self::TooManyUnits { job, .. }
            | Self::QueueFull { job, .. }
            | Self::DuplicateJob { job }
            | Self::ModelMismatch { job, .. } => Some(job),
        }
    }
}

impl fmt::Display for Rejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the scorer refused the request: ")?;

        match self {
            Self::UnsupportedVersion { found, supported } => {
                write!(f, "protocol version {found}; it speaks {supported}")
            }
            Self::Malformed { reason, .. } => write!(f, "malformed: {reason}"),
            Self::TooManyUnits { units, limit, .. } => {
                write!(f, "{units} units; at most {limit} per submit")
            }
            Self::FrameTooLarge { bytes, limit } => {
                write!(f, "a {bytes}-byte frame; at most {limit}")
            }
            Self::QueueFull { capacity, .. } => {
                write!(f, "its queue is full (at most {capacity} units)")
            }
            Self::DuplicateJob { job } => write!(f, "job {job} is unfinished"),
            Self::ModelMismatch {
                expected, actual, ..
            } => write!(f, "it scores with model {expected}, not {actual}"),
        }
    }
}

#[derive(Serialize)]
struct FrameOut<'a, T> {
    version: u32,
    body: &'a T,
}

/// Read after [`check_version`] has accepted the version.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FrameIn<T> {
    #[serde(rename = "version")]
    _version: u32,
    body: T,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameTooLarge {
    pub bytes: usize,
}

impl fmt::Display for FrameTooLarge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "a {}-byte frame; the scorer reads at most {MAX_FRAME_BYTES}",
            self.bytes
        )
    }
}

impl std::error::Error for FrameTooLarge {}

pub fn encode_request(request: &Request) -> Result<Vec<u8>, FrameTooLarge> {
    frame(request)
}

pub fn encode_response(response: &Response) -> Result<Vec<u8>, FrameTooLarge> {
    frame(response)
}

#[expect(
    clippy::expect_used,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn frame<T: Serialize>(body: &T) -> Result<Vec<u8>, FrameTooLarge> {
    let json = serde_json::to_vec(&FrameOut {
        version: VERSION,
        body,
    })
    .expect("wire types always serialize");

    let length = u32::try_from(json.len())
        .ok()
        .filter(|length| *length <= MAX_FRAME_BYTES)
        .ok_or(FrameTooLarge { bytes: json.len() })?;

    let mut frame = Vec::with_capacity(json.len() + 4);
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(&json);

    Ok(frame)
}

/// A request frame's body, refused with the reason a client can act on.
pub fn decode_request(bytes: &[u8]) -> Result<Request, Rejection> {
    let malformed = |job: Option<JobName>, reason: String| Rejection::Malformed { job, reason };

    check_version(bytes).map_err(|error| match error {
        VersionError::Malformed(error) => malformed(None, error.to_string()),
        VersionError::Unsupported(found) => Rejection::UnsupportedVersion {
            found,
            supported: VERSION,
        },
    })?;

    let request = serde_json::from_slice::<FrameIn<RequestIn>>(bytes)
        .map_err(|error| malformed(None, error.to_string()))?
        .body;

    Ok(match request {
        RequestIn::Cancel { job } => Request::Cancel { job },
        RequestIn::Submit {
            job,
            priority,
            model,
            units,
        } => {
            let units = match Units::new(units) {
                Ok(units) => units,
                Err(error) => return Err(error.rejection(job)),
            };

            Request::Submit {
                job,
                priority,
                model,
                units,
            }
        }
    })
}

#[derive(Debug)]
pub enum ResponseError {
    UnsupportedVersion(u32),
    Malformed(serde_json::Error),
}

impl fmt::Display for ResponseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedVersion(found) => {
                write!(
                    f,
                    "the scorer speaks protocol version {found}, not {VERSION}"
                )
            }
            Self::Malformed(error) => write!(f, "malformed scorer response: {error}"),
        }
    }
}

impl std::error::Error for ResponseError {}

pub fn decode_response(bytes: &[u8]) -> Result<Response, ResponseError> {
    check_version(bytes).map_err(|error| match error {
        VersionError::Malformed(error) => ResponseError::Malformed(error),
        VersionError::Unsupported(found) => ResponseError::UnsupportedVersion(found),
    })?;

    serde_json::from_slice::<FrameIn<Response>>(bytes)
        .map(|frame| frame.body)
        .map_err(ResponseError::Malformed)
}

enum VersionError {
    Malformed(serde_json::Error),
    Unsupported(u32),
}

/// Reads only the version, so a frame from another version is named as
/// such rather than as malformed.
fn check_version(bytes: &[u8]) -> Result<(), VersionError> {
    #[derive(Deserialize)]
    struct Versioned {
        version: u32,
    }

    let found = serde_json::from_slice::<Versioned>(bytes)
        .map_err(VersionError::Malformed)?
        .version;

    if found == VERSION {
        Ok(())
    } else {
        Err(VersionError::Unsupported(found))
    }
}

#[derive(Debug)]
pub enum ReadError {
    TooLarge(u32),
    Io(io::Error),
}

/// The next frame's body; `None` once the peer has closed its side,
/// including mid-frame.
pub async fn read_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<Vec<u8>>, ReadError> {
    let mut length = [0; 4];

    match reader.read_exact(&mut length).await {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(ReadError::Io(error)),
    }

    let length = u32::from_be_bytes(length);
    if length > MAX_FRAME_BYTES {
        return Err(ReadError::TooLarge(length));
    }

    let mut body = vec![0; length as usize];
    match reader.read_exact(&mut body).await {
        Ok(_) => Ok(Some(body)),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
        Err(error) => Err(ReadError::Io(error)),
    }
}

#[derive(Serialize)]
struct JobOut<'a> {
    passes: Vec<PassOut<'a>>,
    gate: Option<&'a str>,
}

#[derive(Serialize)]
struct PassOut<'a> {
    prompt: &'a str,
    heads: Vec<&'static str>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobIn {
    passes: Vec<PassIn>,
    #[serde(default)]
    gate: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PassIn {
    prompt: String,
    heads: Vec<String>,
}

impl Serialize for Job {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        JobOut {
            passes: self
                .passes()
                .iter()
                .map(|pass| PassOut {
                    prompt: &pass.prompt,
                    heads: pass.heads.iter().map(|head| head.name()).collect(),
                })
                .collect(),
            gate: self.gate(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Job {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let JobIn { passes, gate } = JobIn::deserialize(deserializer)?;

        let passes = passes
            .into_iter()
            .map(
                |PassIn {
                     prompt,
                     heads: names,
                 }| {
                    let mut heads = BTreeSet::new();

                    for name in names {
                        let head = Head::from_name(&name)
                            .ok_or_else(|| D::Error::custom(format!("unknown head {name}")))?;

                        if !heads.insert(head) {
                            return Err(D::Error::custom(format!("head {name} repeats")));
                        }
                    }

                    Ok(Pass { prompt, heads })
                },
            )
            .collect::<Result<_, _>>()?;

        Job::from_parts(passes, gate).ok_or_else(|| {
            D::Error::custom("a job needs passes each read by some head, and a gate exactly when a design head reads")
        })
    }
}

#[cfg(test)]
mod tests;
