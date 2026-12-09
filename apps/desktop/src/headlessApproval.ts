// State machine for the headless approval and discard form (BL-058).
//
// The backend returns plain error strings and no status codes for these commands
// (crates/app-core/src/headless.rs). This module is the only place that reads those
// strings; every other component decision goes through ApprovalPhase. If the backend
// later returns codes, replace classifyHeadlessError and nothing else changes.

// 'none': no snapshot is held. The other phases describe the held snapshot or the last outcome.
export type ApprovalPhase = 'none' | 'prepared' | 'submitting' | 'admitted' | 'expired' | 'failed';

export type ApprovalErrorKind = 'expired' | 'failed';

// Messages meaning the snapshot is gone or can no longer be approved or discarded.
// Sources: approve_headless_with ("...invalid or expired", "Prepare a headless snapshot first")
// and cancel_headless ("Headless attempt is no longer active").
const EXPIRED_MESSAGES = [
  'Headless snapshot approval is invalid or expired',
  'Prepare a headless snapshot first',
  'Headless attempt is no longer active',
];

export const EXPIRED_NOTICE = 'This snapshot has expired. Prepare a new one.';

export function classifyHeadlessError(message: string): ApprovalErrorKind {
  return EXPIRED_MESSAGES.some(expired => message.includes(expired)) ? 'expired' : 'failed';
}

// Approve: a failed approval keeps the prompt and snapshot (failed) unless the snapshot is gone (expired).
export function phaseAfterApprove(error: string | null): ApprovalPhase {
  if (error === null) return 'admitted';
  return classifyHeadlessError(error) === 'expired' ? 'expired' : 'failed';
}

// Discard: a standalone snapshot cannot run without approval, so it always leaves the form.
// A scheduled snapshot may already be admitted, so it stays until discard succeeds or reports it gone.
export function phaseAfterDiscard(error: string | null, scheduled: boolean): ApprovalPhase {
  if (error === null) return 'none';
  if (classifyHeadlessError(error) === 'expired') return 'expired';
  return scheduled ? 'failed' : 'none';
}

// Scheduled discard is unsafe while admission is in flight: the snapshot may already be queued.
export function canDiscard(phase: ApprovalPhase, scheduled: boolean): boolean {
  return !(phase === 'submitting' && scheduled);
}
