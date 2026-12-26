// What another system gets for its pages. The README says how to use it.

export type {
  AudioDevice,
  AudioDevices,
  Call,
  ChosenDevices,
  End,
  Options,
  Phone,
  PhoneState,
  Status,
  Ticket,
} from "./phone.ts";
export { createPhone } from "./phone.ts";
export { dialled, isEmergency } from "./sip.ts";
