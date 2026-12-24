// Always beside words that say the same, so screen readers skip them.

export function WarningIcon() {
  return (
    <svg className="icon" viewBox="0 0 20 20" aria-hidden="true">
      <path d="M10 1.5 19.2 18H.8Z" fill="currentColor" />
      <path d="M9 7h2v6H9zM9 14.2h2v2H9z" className="icon-cut" />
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
