import type { Status } from "../api.ts";
import { emergencyWarning, NOT_FROM_DESKS } from "../emergency.ts";
import { NoPhoneIcon } from "./icons.tsx";

interface EmergencyProps {
  status: Status | null;
  /** The person may not be in the office, and could take "these phones" for their own. */
  isElsewhere?: boolean;
}

/** Above everything else, on every page, for as long as it is so. */
export function EmergencyWarning({ status, isElsewhere = false }: EmergencyProps) {
  const warning = isElsewhere ? NOT_FROM_DESKS : emergencyWarning(status);
  if (warning === null) return null;
  return (
    <aside className="no-line" aria-label="Emergency calls">
      <p className="inside">
        <NoPhoneIcon />
        <strong>{warning}</strong>{" "}
        {isElsewhere ? "Call from a mobile phone." : "In an emergency, call from a mobile phone."}
      </p>
    </aside>
  );
}
