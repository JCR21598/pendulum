//! The single entry point for every transport: validate a request, run it, return a typed reply.

use crate::contract::{DiagnosticsReport, Reply, Request, Response, TextFile, WorkspaceInfo, parse_request};
use crate::error::{CoreError, ErrorCode};
use crate::files::{MAX_PDF_BYTES, MAX_TEXT_BYTES, read_pdf, read_text};
use crate::process::{ToolchainSearch, detect_toolchain};
use crate::scope::Scope;
use std::path::PathBuf;

/// What the host tells the core at startup.
#[derive(Debug, Clone)]
pub struct CoreConfig {
    pub name: String,
    /// Source files: `file.readText` reads only from here.
    pub project_root: PathBuf,
    /// Build output, kept outside the project: `file.readPdf` reads only from here.
    pub output_root: PathBuf,
    pub main_file: String,
    pub pdf_file: String,
    pub toolchain: ToolchainSearch,
}

pub type DiagnosticsSink = Box<dyn Fn(&DiagnosticsReport) + Send + Sync>;

pub struct Core {
    config: CoreConfig,
    project: Scope,
    output: Scope,
    diagnostics: Option<DiagnosticsSink>,
}

impl Core {
    pub fn new(config: CoreConfig) -> Result<Self, CoreError> {
        let project = Scope::new(&config.project_root)?;
        let output = Scope::new(&config.output_root)?;
        Ok(Self { config, project, output, diagnostics: None })
    }

    /// Enable `diagnostics.report`. Only measurement runs install a sink.
    pub fn with_diagnostics(mut self, sink: DiagnosticsSink) -> Self {
        self.diagnostics = Some(sink);
        self
    }

    /// Validate a JSON request and run it.
    pub fn handle_value(&self, value: serde_json::Value) -> Result<Reply, CoreError> {
        self.handle(parse_request(value)?)
    }

    pub fn handle(&self, request: Request) -> Result<Reply, CoreError> {
        match request {
            Request::WorkspaceOpen => Ok(Reply::Json(Response::Workspace(WorkspaceInfo {
                name: self.config.name.clone(),
                main_file: self.config.main_file.clone(),
                pdf_file: self.config.pdf_file.clone(),
            }))),
            Request::FileReadText(args) => {
                let text = read_text(&self.project, &args.path, MAX_TEXT_BYTES)?;
                Ok(Reply::Json(Response::Text(TextFile { path: args.path, text })))
            }
            Request::FileReadPdf(args) => Ok(Reply::Bytes(read_pdf(&self.output, &args.path, MAX_PDF_BYTES)?)),
            Request::ToolchainDetect => Ok(Reply::Json(Response::Toolchain(detect_toolchain(&self.config.toolchain)))),
            Request::DiagnosticsReport(report) => {
                let sink = self
                    .diagnostics
                    .as_ref()
                    .ok_or_else(|| CoreError::new(ErrorCode::Forbidden, "diagnostics are disabled"))?;
                sink(&report);
                Ok(Reply::Json(Response::Ack))
            }
        }
    }
}
