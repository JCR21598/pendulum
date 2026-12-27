//! Generated contract artifacts: TypeScript types for the UI and a JSON Schema for reviewers and
//! other transports. `tests/artifacts.rs` fails when the committed copies are stale; run
//! `npm run contract` to regenerate them.

use crate::contract::{
    BuildArgs, BuildLog, BuildOutcome, BuildReport, BuildStart, BuildTrigger, BuiltPdf, CloseArgs, CloseStep, CopyArgs,
    DiagnosticsReport, FileArgs, FolderEntry, FolderListing, IdArgs, LogArgs, MoveArgs, ProjectArgs, ProjectChanges,
    ProjectEvent, Recovery, Request, Response, SessionEvent, TaskArgs, TexFilesArgs, TexPackagesArgs, TextFile,
    ToolchainProgress, TrustArgs, WorkspaceInfo, WrittenFile,
};
use crate::diagnostics::Diagnostic;
use crate::error::{CoreError, ErrorCode};
use crate::managed::{
    ManagedTexFinished, ManagedTexInstallation, ManagedTexOffer, ManagedTexOutcome, ManagedTexStatus, ManagedTexStep,
    ManagedTexTask, ManagedTexWork, TexPackage,
};
use crate::process::Program;
use crate::qa::{
    QaCompile, QaCompileArgs, QaCompileStatus, QaDiagnostic, QaEditArgs, QaOpenFile, QaPdf, QaPdfStatus,
    QaRecoverAction, QaRecoverArgs, QaReply, QaSaveArgs, QaSeverity, QaState, QaStateArgs, QaToolchain,
    QaToolchainStatus, QaUiCommand, QaWindow,
};
use crate::recent::RecentProject;
use crate::recovery::{DiskState, RecoveryEdit, RecoveryWrite};
use crate::scope::{EntryKind, StrandedEntry};
use crate::settings::{Bibliography, Engine, ProjectSettings, SettingsIssue, SettingsUpdate};
use crate::toolchain::{
    Distribution, DistributionKind, Severity, ToolState, ToolStatus, ToolchainIssue, ToolchainStatus,
};
use ts_rs::TS;

/// Committed TypeScript bindings, relative to the repository root.
pub const TYPESCRIPT_PATH: &str = "src/platform/bindings.ts";
/// Committed JSON Schema, relative to the repository root.
pub const SCHEMA_PATH: &str = "crates/pendulum-core/schema/contract.schema.json";

pub fn typescript_bindings() -> String {
    let cfg = ts_rs::Config::new();
    let decls = [
        Request::decl(&cfg),
        FileArgs::decl(&cfg),
        CopyArgs::decl(&cfg),
        IdArgs::decl(&cfg),
        RecoveryWrite::decl(&cfg),
        MoveArgs::decl(&cfg),
        ProjectArgs::decl(&cfg),
        TrustArgs::decl(&cfg),
        TaskArgs::decl(&cfg),
        BuildArgs::decl(&cfg),
        BuildTrigger::decl(&cfg),
        LogArgs::decl(&cfg),
        BuiltPdf::decl(&cfg),
        TexFilesArgs::decl(&cfg),
        TexPackagesArgs::decl(&cfg),
        SettingsUpdate::decl(&cfg),
        CloseArgs::decl(&cfg),
        CloseStep::decl(&cfg),
        DiagnosticsReport::decl(&cfg),
        Response::decl(&cfg),
        WorkspaceInfo::decl(&cfg),
        ProjectSettings::decl(&cfg),
        SettingsIssue::decl(&cfg),
        Engine::decl(&cfg),
        Bibliography::decl(&cfg),
        FolderListing::decl(&cfg),
        FolderEntry::decl(&cfg),
        EntryKind::decl(&cfg),
        RecentProject::decl(&cfg),
        TextFile::decl(&cfg),
        WrittenFile::decl(&cfg),
        Recovery::decl(&cfg),
        RecoveryEdit::decl(&cfg),
        DiskState::decl(&cfg),
        StrandedEntry::decl(&cfg),
        ToolchainStatus::decl(&cfg),
        ToolStatus::decl(&cfg),
        ToolState::decl(&cfg),
        Program::decl(&cfg),
        Distribution::decl(&cfg),
        DistributionKind::decl(&cfg),
        ToolchainIssue::decl(&cfg),
        Severity::decl(&cfg),
        SessionEvent::decl(&cfg),
        ProjectEvent::decl(&cfg),
        ToolchainProgress::decl(&cfg),
        BuildStart::decl(&cfg),
        BuildReport::decl(&cfg),
        BuildOutcome::decl(&cfg),
        Diagnostic::decl(&cfg),
        BuildLog::decl(&cfg),
        ProjectChanges::decl(&cfg),
        ManagedTexStatus::decl(&cfg),
        ManagedTexFinished::decl(&cfg),
        ManagedTexOutcome::decl(&cfg),
        ManagedTexOffer::decl(&cfg),
        ManagedTexInstallation::decl(&cfg),
        ManagedTexWork::decl(&cfg),
        ManagedTexTask::decl(&cfg),
        ManagedTexStep::decl(&cfg),
        TexPackage::decl(&cfg),
        CoreError::decl(&cfg),
        ErrorCode::decl(&cfg),
        QaUiCommand::decl(&cfg),
        QaStateArgs::decl(&cfg),
        QaEditArgs::decl(&cfg),
        QaSaveArgs::decl(&cfg),
        QaRecoverArgs::decl(&cfg),
        QaRecoverAction::decl(&cfg),
        QaReply::decl(&cfg),
        QaState::decl(&cfg),
        QaOpenFile::decl(&cfg),
        QaToolchain::decl(&cfg),
        QaToolchainStatus::decl(&cfg),
        QaCompileArgs::decl(&cfg),
        QaCompile::decl(&cfg),
        QaCompileStatus::decl(&cfg),
        QaDiagnostic::decl(&cfg),
        QaSeverity::decl(&cfg),
        QaPdf::decl(&cfg),
        QaPdfStatus::decl(&cfg),
        QaWindow::decl(&cfg),
    ];
    let mut out =
        String::from("// Generated from crates/pendulum-core by `npm run contract`. Do not edit by hand.\n\n");
    for decl in decls {
        out.push_str("export ");
        out.push_str(&decl);
        out.push_str("\n\n");
    }
    out.truncate(out.trim_end().len());
    out.push('\n');
    out
}

pub fn json_schema() -> String {
    let mut generator = schemars::generate::SchemaSettings::draft2020_12().into_generator();
    let request = generator.subschema_for::<Request>();
    let response = generator.subschema_for::<Response>();
    let error = generator.subschema_for::<CoreError>();
    let event = generator.subschema_for::<SessionEvent>();
    let qa_command = generator.subschema_for::<QaUiCommand>();
    let defs = generator.take_definitions(true);
    let schema = serde_json::json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "Pendulum core contract",
        "description": "Requests the UI may send, the JSON replies and errors it gets back, and the events it is sent about background work. `file.readPdf` and `build.readPdf` reply with raw PDF bytes instead of JSON. In QA builds the host also sends the UI `qaCommand`s, which it answers with `qa.reply`. Generated from crates/pendulum-core; do not edit by hand.",
        "properties": { "request": request, "response": response, "error": error, "event": event, "qaCommand": qa_command },
        "$defs": defs,
    });
    let mut text = serde_json::to_string_pretty(&schema).expect("schema serializes");
    text.push('\n');
    text
}
