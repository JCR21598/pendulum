import type { ErrorCode } from "./bindings";
import { PlatformError } from "./platform";

/**
 * What a failed call says about the file it was for: it was `changed` by something else, is
 * `missing`, or can't be shown in the editor. `other` says nothing about the file.
 */
export type FileProblem = "changed" | "missing" | "notText" | "tooLarge" | "other";

/**
 * Every code the core can send. As a full record, it doesn't compile while a code the core gained
 * is missing here, so each new one gets a decision instead of passing for an unknown error.
 */
const CORE_ERRORS: Record<ErrorCode, FileProblem> = {
  invalidRequest: "other",
  payloadTooLarge: "other",
  pathRejected: "other",
  notFound: "missing",
  fileTooLarge: "tooLarge",
  changedOnDisk: "changed",
  alreadyExists: "other",
  permissionDenied: "other",
  invalidName: "other",
  notText: "notText",
  notPdf: "other",
  processRejected: "other",
  processFailed: "other",
  isolationUnavailable: "other",
  sessionEnded: "other",
  readOnly: "other",
  forbidden: "other",
  io: "other",
};

export const isErrorCode = (code: unknown): code is ErrorCode => typeof code === "string" && Object.hasOwn(CORE_ERRORS, code);

export function fileProblem(error: unknown): FileProblem {
  return error instanceof PlatformError && isErrorCode(error.code) ? CORE_ERRORS[error.code] : "other";
}
