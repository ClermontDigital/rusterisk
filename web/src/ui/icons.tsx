// Always beside words that say the same, so screen readers skip them.

export function WarningIcon() {
  return (
    <svg className="icon" viewBox="0 0 20 20" aria-hidden="true">
      <path d="M10 1.5 19.2 18H.8Z" fill="currentColor" />
      <path d="M9 7h2v6H9zM9 14.2h2v2H9z" className="icon-cut" />
    </svg>
  );
}

/** The same drawing is in index.html, for as long as no script runs. */
export function NoPhoneIcon() {
  return (
    <svg className="icon" viewBox="0 0 20 20" aria-hidden="true">
      <path
        d="M2.5 5.2C2.5 3.6 3.7 2.4 5.2 2.2L7.6 6.5 5.8 8.3C6.8 10.7 9.3 13.2 11.7 14.2L13.5 12.4 17.8 14.8C17.6 16.3 16.4 17.5 14.8 17.5 8 17.5 2.5 12 2.5 5.2Z"
        fill="currentColor"
      />
      <path d="M2.5 17.5 17.5 2.5" className="icon-gap" />
      <path d="M2.5 17.5 17.5 2.5" className="icon-slash" />
    </svg>
  );
}

export function DoneIcon() {
  return (
    <svg className="icon" viewBox="0 0 20 20" aria-hidden="true">
      <circle cx="10" cy="10" r="9" fill="currentColor" />
      <path d="m5.6 10.3 3 3 5.8-6.4" className="icon-line" />
    </svg>
  );
}
