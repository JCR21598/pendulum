//! The single entry point for every transport: validate a request, run it, return a typed reply.

use crate::contract::{DiagnosticsReport, Reply, Request, Response, TextFile, WorkspaceInfo, parse_request};
use crate::error::{CoreError, ErrorCode};
use crate::files::{MAX_PDF_BYTES, MAX_TEXT_BYTES, read_pdf, read_text, write_text};
use crate::process::{ToolchainSearch, detect_toolchain};
use crate::qa::QaReply;
use crate::scope::Scope;
use std::path::PathBuf;
use std::sync::{RwLock, RwLockReadGuard};

/// What the host tells the core about the project to open.
#[derive(Debug, Clone)]
pub struct CoreConfig {
    pub name: String,
    /// Source files: `file.readText` and `file.writeText` reach only files in here.
    pub project_root: PathBuf,
    /// Build output, kept outside the project: `file.readPdf` reads only from here.
    pub output_root: PathBuf,
    pub main_file: String,
    pub pdf_file: String,
    pub toolchain: ToolchainSearch,
}

pub type DiagnosticsSink = Box<dyn Fn(&DiagnosticsReport) + Send + Sync>;
pub type QaSink = Box<dyn Fn(QaReply) + Send + Sync>;

struct Project {
    config: CoreConfig,
    sources: Scope,
    output: Scope,
}

impl Project {
    fn open(config: CoreConfig) -> Result<Self, CoreError> {
        let sources = Scope::new(&config.project_root)?;
        let output = Scope::new(&config.output_root)?;
        Ok(Self { config, sources, output })
    }
}

pub struct Core {
    project: RwLock<Project>,
    diagnostics: Option<DiagnosticsSink>,
    qa: Option<QaSink>,
}

impl Core {
    pub fn new(config: CoreConfig) -> Result<Self, CoreError> {
        Ok(Self { project: RwLock::new(Project::open(config)?), diagnostics: None, qa: None })
    }

    /// Enable `diagnostics.report`. Only measurement runs install a sink.
    pub fn with_diagnostics(mut self, sink: DiagnosticsSink) -> Self {
        self.diagnostics = Some(sink);
        self
    }

    /// Enable `qa.reply`. Only QA builds, started in QA mode, install a sink.
    pub fn with_qa(mut self, sink: QaSink) -> Self {
        self.qa = Some(sink);
        self
    }

    /// Switch to another project. Requests already running finish against the old one; the UI
    /// must reload to pick the new one up.
    pub fn open_project(&self, config: CoreConfig) -> Result<(), CoreError> {
        let project = Project::open(config)?;
        *self.project.write().unwrap_or_else(|e| e.into_inner()) = project;
        Ok(())
    }

    fn project(&self) -> RwLockReadGuard<'_, Project> {
        // A panic while switching projects can't leave a half-built `Project`: it is swapped whole.
        self.project.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Validate a JSON request and run it.
    pub fn handle_value(&self, value: serde_json::Value) -> Result<Reply, CoreError> {
        self.handle(parse_request(value)?)
    }

    pub fn handle(&self, request: Request) -> Result<Reply, CoreError> {
        match request {
            Request::WorkspaceOpen => {
                let config = &self.project().config;
                Ok(Reply::Json(Response::Workspace(WorkspaceInfo {
                    name: config.name.clone(),
                    main_file: config.main_file.clone(),
                    pdf_file: config.pdf_file.clone(),
                })))
            }
            Request::FileReadText(args) => {
                let text = read_text(&self.project().sources, &args.path, MAX_TEXT_BYTES)?;
                Ok(Reply::Json(Response::Text(TextFile { path: args.path, text })))
            }
            Request::FileWriteText(file) => {
                write_text(&self.project().sources, &file.path, &file.text, MAX_TEXT_BYTES)?;
                Ok(Reply::Json(Response::Ack))
            }
            Request::FileReadPdf(args) => {
                Ok(Reply::Bytes(read_pdf(&self.project().output, &args.path, MAX_PDF_BYTES)?))
            }
            Request::ToolchainDetect => {
                let toolchain = self.project().config.toolchain.clone();
                Ok(Reply::Json(Response::Toolchain(detect_toolchain(&toolchain))))
            }
            Request::DiagnosticsReport(report) => {
                let sink = self
                    .diagnostics
                    .as_ref()
                    .ok_or_else(|| CoreError::new(ErrorCode::Forbidden, "diagnostics are disabled"))?;
                sink(&report);
                Ok(Reply::Json(Response::Ack))
            }
            Request::QaReply(reply) => {
                let sink = self.qa.as_ref().ok_or_else(|| CoreError::new(ErrorCode::Forbidden, "QA mode is off"))?;
                sink(*reply);
                Ok(Reply::Json(Response::Ack))
            }
        }
    }
}
