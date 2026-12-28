// What the pages about phone lines ask the server for. It comes with them, so that nobody else has to
// wait for it.

import {
  type AddedLine,
  type AddedOffice,
  type Applied,
  asked,
  type ChangedHours,
  type Confirmation,
  type HoursList,
  type HoursPlan,
  LIST,
  type Limits,
  type LineList,
  type LineSettings,
  type LinesApplied,
  type NewGroup,
  type NewLine,
  type NewNumbers,
  type NumberTarget,
  type Office,
  type OfficeSettings,
  type OurNumber,
  request,
  seg,
  type Tried,
  type WhenClosed,
  type Without,
} from "./api.ts";

const HOURS = "hours";
const LINES = "lines";
const LIMITS = "limits";
const NUMBERS = "numbers";
const OFFICES = "offices";

export const lineApi = {
  lines: (background: boolean, signal?: AbortSignal) =>
    request<LineList>("GET", LINES, { background, signal }),
  addLine: (line: NewLine, confirm: Confirmation | null) =>
    asked<AddedLine>("POST", LINES, line, confirm, LINES),
  changeLine: (id: number, change: Partial<LineSettings> & Without, confirm: Confirmation | null) =>
    asked<LinesApplied>("PATCH", `${LINES}/${id}`, change, confirm, LINES),
  removeLine: (id: number, without: Without, confirm: Confirmation | null) =>
    asked<LinesApplied>("DELETE", `${LINES}/${id}`, without, confirm, LINES),
  setCallback: (id: number, callback: string, confirm: Confirmation | null) =>
    asked<LinesApplied>("PUT", `${LINES}/${id}/emergency`, { callback }, confirm, LINES),
  removeCallback: (id: number, without: Without, confirm: Confirmation | null) =>
    asked<LinesApplied>("DELETE", `${LINES}/${id}/emergency`, without, confirm, LINES),
  proveLine: (id: number, tried: Tried, confirm: Confirmation | null) =>
    asked<LinesApplied>("PUT", `${LINES}/${id}/proof`, tried, confirm, LINES),
  takeBackProof: (id: number) =>
    request<LinesApplied>("DELETE", `${LINES}/${id}/proof`, { shownBy: LINES }),
  orderLines: (lines: number[], confirm: Confirmation | null) =>
    asked<LinesApplied>("PUT", `${LINES}/order`, { lines }, confirm, LINES),
  renameLine: (id: number, name: string) =>
    request<Applied>("PUT", `${LINES}/${id}/name`, { body: { name }, shownBy: LINES }),
  /** Null until there is a line. */
  limits: (background: boolean, signal?: AbortSignal) =>
    request<Limits | null>("GET", LIMITS, { background, signal }),
  changeLimits: (limits: Limits, confirm: Confirmation | null) =>
    asked<LinesApplied>("PUT", LIMITS, limits, confirm, LIMITS),

  numbers: (background: boolean, signal?: AbortSignal) =>
    request<OurNumber[]>("GET", NUMBERS, { background, signal }),
  addNumbers: (numbers: NewNumbers, confirm: Confirmation | null) =>
    asked<LinesApplied>("POST", NUMBERS, numbers, confirm, NUMBERS),
  changeNumbers: (
    numbers: string[],
    change: { line?: number; target?: NumberTarget; when_closed?: WhenClosed | null },
    confirm: Confirmation | null,
  ) => asked<LinesApplied>("PATCH", NUMBERS, { numbers, ...change }, confirm, NUMBERS),
  removeNumbers: (numbers: string[], confirm: Confirmation | null) =>
    asked<LinesApplied>("DELETE", NUMBERS, { numbers }, confirm, NUMBERS),
  nameNumber: (number: string, name: string | null) =>
    request<Applied>("PUT", `${NUMBERS}/${seg(number)}/name`, { body: { name }, shownBy: NUMBERS }),

  hours: (background: boolean, signal?: AbortSignal) =>
    request<HoursList>("GET", HOURS, { background, signal }),
  addHours: (plan: HoursPlan) => request<NewGroup>("POST", HOURS, { body: plan, shownBy: HOURS }),
  /** `version` is that of the hours as they were read. The server refuses if they are others now. */
  changeHours: (id: number, plan: HoursPlan, version: string) =>
    request<ChangedHours>("PUT", `${HOURS}/${id}`, { body: { ...plan, version }, shownBy: HOURS }),
  removeHours: (id: number) => request<Applied>("DELETE", `${HOURS}/${id}`, { shownBy: HOURS }),

  offices: (background: boolean, signal?: AbortSignal) =>
    request<Office[]>("GET", OFFICES, { background, signal }),
  addOffice: (office: OfficeSettings & { name: string }, confirm: Confirmation | null) =>
    asked<AddedOffice>("POST", OFFICES, office, confirm, OFFICES),
  changeOffice: (id: number, change: Partial<OfficeSettings>, confirm: Confirmation | null) =>
    asked<LinesApplied>("PATCH", `${OFFICES}/${id}`, change, confirm, OFFICES),
  removeOffice: (id: number, confirm: Confirmation | null) =>
    asked<LinesApplied>("DELETE", `${OFFICES}/${id}`, {}, confirm, OFFICES),
  /** Null: nobody knows where they stand. */
  placeDeskPhones: (office: number | null, phones: string[], confirm: Confirmation | null) =>
    asked<LinesApplied>("PUT", "desk-phones/office", { office, phones }, confirm, LIST),
  renameOffice: (id: number, name: string) =>
    request<Applied>("PUT", `${OFFICES}/${id}/name`, { body: { name }, shownBy: OFFICES }),
};
