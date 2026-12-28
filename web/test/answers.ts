// What the server really answers. A test of the server writes the file, and fails when it answers
// anything else. When a name changes there, "npm run check" fails here until api.ts has it too.

import real from "../../server/tests/answers.json" with { type: "json" };
import type {
  Account,
  AddedLine,
  AddedOffice,
  Applied,
  AuditEntry,
  AuditPage,
  ChangedHours,
  Enrolment,
  Extension,
  Group,
  HoursList,
  Invitation,
  Limits,
  LineList,
  LinesApplied,
  LinkedMessage,
  NewExtension,
  NewGroup,
  NewPhone,
  Office,
  OurNumber,
  Pairing,
  RecoveryCodes,
  SessionState,
  Status,
  Voicemail,
} from "../src/api.ts";
import type { Elsewhere, NoRoute } from "../src/help.ts";
import type { AddedConnection, Connection, NewSecret, PageOrigin } from "../src/system-api.ts";

/** The same with any text where only some are right, because a file cannot say which those are. */
type Written<T> = T extends string
  ? string
  : T extends object
    ? { [Name in keyof T]: Written<T[Name]> }
    : T;

type Statuses =
  | "fine"
  | "busy"
  | "not_known_yet"
  | "unreachable"
  | "silent"
  | "wrong_user"
  | "other_version"
  | "other_database"
  | "nonsense"
  | "unsaved"
  | "left_out"
  | "not_taken"
  | "held"
  | "previous"
  | "emergency_only"
  | "goes_back"
  | "second_places"
  | "line_password"
  | "callback_without_phone"
  | "line_untried"
  | "line_tried"
  | "older_copy"
  | "failing"
  | "unreadable"
  | "no_voicemail";

/** What stands beside the code of an error, where that says more. */
interface Details {
  field?: string;
  /** Which one of several. */
  at?: number;
  used_by?: { kind: string; id: string | number; name: string; why: string }[];
  more?: number;
  can_call_outside?: { extensions: number; phones: number };
  settings?: string[];
  most?: number;
  row?: string;
  rule?: string;
  offices?: (Lost & { kind: string; why: string })[];
  emergency?: {
    lines: string[];
    offices: Lost[];
    phones: Written<Elsewhere>[];
    proofs: string[];
  };
  ends_calls?: number | null;
  office?: { id: number; name: string };
}

/** An office without a route for calls to 000. */
type Lost = Written<NoRoute>;

interface Answers {
  "GET status": Record<Statuses, Written<Status>>;
  "GET session": {
    [State in SessionState["state"]]: Written<Extract<SessionState, { state: State }>>;
  };
  "GET extensions": Written<Extension[]>;
  "GET extensions/101/voicemail": Written<Voicemail>;
  "GET voicemail-link": Written<LinkedMessage>;
  "GET audit": Written<AuditPage>;
  "audit entry of offices/1": Written<AuditEntry>;
  "GET accounts": Written<Account[]>;
  "GET offices": Written<Office[]>;
  "POST extensions": Written<NewExtension>;
  "POST extensions, one that calls outside": Written<NewExtension>;
  "POST extensions/101/devices": Written<NewPhone>;
  "POST extensions/101/pairing": Written<Pairing>;
  "POST accounts": Written<Invitation>;
  "POST account/authenticator/start": Written<Enrolment>;
  "POST account/authenticator/finish": Written<RecoveryCodes>;
  "PATCH extensions/101": Applied;
  "PATCH extensions/101/voicemail": Applied;
  "PATCH offices/1": Written<LinesApplied>;
  "DELETE devices/d1": Applied;
  "DELETE extensions/101": Applied;
  "POST extensions/101/new-person": Applied;
  "POST engine/try-again": Applied;
  "GET groups": Written<Group[]>;
  "GET extensions, one goes to a group": Written<Extension[]>;
  "POST groups": NewGroup;
  "PATCH groups/1": Applied;
  "DELETE groups/1": Applied;
  "PUT extensions/101/unanswered": Applied;
  "audit entry of groups/1": Written<AuditEntry>;
  "POST lines": Written<AddedLine>;
  "PATCH lines/1": Written<LinesApplied>;
  "GET lines": Written<LineList>;
  "GET lines, without the settings": Written<LineList>;
  "GET lines, one signs in": Written<LineList>;
  "GET lines, one with a lost password": Written<LineList>;
  "GET lines, nobody can be rung": Written<LineList>;
  "GET lines, one without a route": Written<LineList>;
  "GET lines, one in trouble": Written<LineList>;
  "GET lines, one that was tried": Written<LineList>;
  "PUT lines/1/proof": Written<LinesApplied>;
  "DELETE lines/1/proof": Written<LinesApplied>;
  "errors about proofs": { error: { code: string; message: string } & Details }[];
  "audit entries of proofs": Written<AuditEntry[]>;
  "GET limits": Written<Limits>;
  "PUT extensions/101/outside": Written<LinesApplied>;
  "GET extensions, one shows a number": Written<Extension[]>;
  "GET numbers, one is shown": Written<OurNumber[]>;
  "audit entries of calls to the outside": Written<AuditEntry[]>;
  "audit entries of phones that call outside": Written<AuditEntry[]>;
  "errors about calls to the outside": { error: { code: string; message: string } & Details }[];
  "GET offices, one with a line": Written<Office[]>;
  "GET offices, several": Written<Office[]>;
  "GET extensions, one in another office": Written<Extension[]>;
  "POST offices": Written<AddedOffice>;
  "PUT desk-phones/office": Written<LinesApplied>;
  "audit entries of offices": Written<AuditEntry[]>;
  "errors about offices": { error: { code: string; message: string } & Details }[];
  "audit entry of lines/1": Written<AuditEntry>;
  "audit entry of lines/1, which signs in now": Written<AuditEntry>;
  "audit entry of lines/1, with another password": Written<AuditEntry>;
  "GET numbers": Written<OurNumber[]>;
  "POST numbers": Written<LinesApplied>;
  "PATCH numbers": Written<LinesApplied>;
  "PUT numbers/+61755501235/name": Applied;
  "DELETE numbers": Written<LinesApplied>;
  "audit entries of numbers": Written<AuditEntry[]>;
  "GET hours": Written<HoursList>;
  "POST hours": NewGroup;
  "PUT hours/1": ChangedHours;
  "DELETE hours/1": Applied;
  "GET numbers, one with hours": Written<OurNumber[]>;
  "audit entries of hours": Written<AuditEntry[]>;
  "errors about hours": { error: { code: string; message: string } & Details }[];
  "errors about numbers": { error: { code: string; message: string } & Details }[];
  "PUT lines/1/emergency": Written<LinesApplied>;
  "DELETE lines/1/emergency": Written<LinesApplied>;
  "audit entries of routes": Written<AuditEntry[]>;
  "errors about routes": { error: { code: string; message: string } & Details }[];
  "GET origins": Written<PageOrigin[]>;
  "POST origins": Applied;
  "DELETE origins": Applied;
  "GET connections": Written<Connection[]>;
  "POST connections": Written<AddedConnection>;
  "POST connections/1/secret": Written<NewSecret>;
  "DELETE connections/1": Applied;
  "PUT extensions/101/connection": Applied;
  "PUT extensions/101/browser": Applied;
  "GET extensions, one of another system": Written<Extension[]>;
  "audit entries of other systems": Written<AuditEntry[]>;
  /** The form of every refusal. */
  error: { error: { code: string; message: string } };
  /** `field` is there when one field of the request is wrong. */
  "errors of offices/1": { error: { code: string; message: string; field?: string } }[];
  "errors about groups": { error: { code: string; message: string } & Details }[];
  "errors about lines": { error: { code: string; message: string } & Details }[];
}

export const REAL: Answers = real;

/** The names that the server sends and the types do not have, such as "engine_status.legs". */
type Unknown<Sent, Known, In extends string> = Sent extends readonly (infer One)[]
  ? Known extends readonly (infer Other)[]
    ? Unknown<One, Other, In>
    : never
  : Sent extends object
    ? {
        [Name in keyof Sent & string]-?: Name extends NameIn<Known>
          ? Unknown<Sent[Name], NonNullable<ValueIn<Known, Name>>, Name>
          : `${In}.${Name}`;
      }[keyof Sent & string]
    : never;

/** Every name in any of several forms, such as those of a target. */
type NameIn<Known> = Known extends unknown ? keyof Known : never;
type ValueIn<Known, Name> = Known extends unknown
  ? Name extends keyof Known
    ? Known[Name]
    : never
  : never;

/**
 * What the pages leave out on purpose, and why. "npm run check" fails here for any other name that
 * they do not know, and for one that the server does not send any more.
 */
export const NOT_SHOWN: Record<Unknown<typeof real, Answers, "">, string> = {
  "engine_status.memory_kb": "The engine warns when it is too much.",
  "engine_status.processor_ms": "It says nothing that an office could act on.",
  "engine_status.dropped": "For whoever runs the server. It does not stop calls.",
};
