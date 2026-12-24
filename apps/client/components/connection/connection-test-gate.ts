/**
 * Pure gate logic for the account-edit connection test.
 *
 * On save of an existing account whose server settings changed, the
 * form runs the existing `connections.imap.test` procedure before
 * persisting. A failed IMAP/SMTP check must be shown with the server
 * error and a "save anyway" escape — never silently accepted (a
 * closed SMTP port previously saved with no warning at all).
 */

export interface ServerFieldsLike {
  host: string;
  port: number;
  security: string;
  username: string;
}

const sameServer = (a: ServerFieldsLike, b: ServerFieldsLike): boolean =>
  a.host.trim() === b.host.trim() &&
  a.port === b.port &&
  a.security === b.security &&
  a.username.trim() === b.username.trim();

/** True when either server's settings differ from the saved ones. */
export function serverSettingsChanged(
  initial: { imap: ServerFieldsLike; smtp: ServerFieldsLike } | undefined,
  imap: ServerFieldsLike,
  smtp: ServerFieldsLike,
): boolean {
  if (!initial) return true;
  return !sameServer(initial.imap, imap) || !sameServer(initial.smtp, smtp);
}

export interface ConnectionTestSide {
  ok: boolean;
  error?: string;
  kind?: string;
}

/**
 * True when the password field is empty. The backend has no
 * "reuse the stored password" path for password auth: `save_imap`
 * rejects an empty password in `validate_connection_inputs` and
 * validates the supplied credential with a real IMAP login before
 * storing it. So an empty field must surface a field error the user
 * can act on, never a silent no-op (and never a fake "keep stored").
 * Whitespace counts as entered: it is a (wrong) password the server
 * will reject with its own error, matching the backend's check.
 */
export function isPasswordMissing(password: string): boolean {
  return password.length === 0;
}

export interface ConnectionTestResultLike {
  imap: ConnectionTestSide;
  smtp: ConnectionTestSide;
}

/** Human-readable failure lines for a failed connection test. */
export function connectionTestProblems(result: ConnectionTestResultLike): string[] {
  const problems: string[] = [];
  if (!result.imap.ok) {
    problems.push(`IMAP: ${result.imap.error?.trim() || 'connection failed'}`);
  }
  if (!result.smtp.ok) {
    problems.push(`SMTP: ${result.smtp.error?.trim() || 'connection failed'}`);
  }
  return problems;
}
