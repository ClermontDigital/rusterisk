// Two phone lines, for the tests of all pages that are about them.

import type { LineList, PhoneLine } from "../src/api.ts";
import { NO_LINES } from "./page.ts";

export const LINE: PhoneLine = {
  id: 7,
  place: 1,
  name: "Reception",
  office: 1,
  server: "sip.provider.example",
  port: null,
  networks: ["203.0.113.0/24", "198.51.100.20"],
  inside: false,
  domain: null,
  from_user: null,
  shown_in: "asserted_identity",
  sends: "national",
  calls: 4,
  minutes_a_day: 500,
  our_port: 5062,
  sign_in: null,
  main_number: "+61755501234",
  target: { kind: "extension", extension: "101" },
  callback: "102",
  state: "not_used_yet",
  emergency_missing: ["not_used_yet", "proof"],
};
export const SALES: PhoneLine = {
  ...LINE,
  id: 8,
  place: 2,
  name: "Sales",
  main_number: "+61491570156",
  target: { kind: "not_in_use" },
  callback: null,
  emergency_missing: ["not_used_yet", "route", "proof"],
};

export const list = (...items: PhoneLine[]): LineList => ({ ...NO_LINES, next_port: 5064, items });
