// What the server really answers. A test of the server writes the file, and fails when it answers
// anything else. When a name changes there, "npm run check" fails here until api.ts has it too.

import real from "../../server/tests/answers.json" with { type: "json" };
import type {
  Account,
  AuditPage,
  Enrolment,
  Extension,
  Invitation,
  NewExtension,
  NewPhone,
  Pairing,
  SessionState,
  Status,
  Voicemail,
} from "../src/api.ts";

/** The same with any text where only some are right, because a file cannot say which those are. */
type Written<T> = T extends string
  ? string
  : T extends object
    ? { [Name in keyof T]: Written<T[Name]> }
    : T;

type Statuses = "fine" | "left_out" | "unreachable" | "previous" | "emergency_only";

export const REAL: {
  "GET status": Record<Statuses, Written<Status>>;
  "GET session": Written<Extract<SessionState, { state: "signed_in" }>>;
  "GET extensions": Written<Extension[]>;
  "GET extensions/101/voicemail": Written<Voicemail>;
  "GET audit": Written<AuditPage>;
  "GET accounts": Written<Account[]>;
  "POST extensions": Written<NewExtension>;
  "POST extensions/101/devices": Written<NewPhone>;
  "POST extensions/101/pairing": Written<Pairing>;
  "POST accounts": Written<Invitation>;
  "POST account/authenticator/start": Written<Enrolment>;
} = real;
