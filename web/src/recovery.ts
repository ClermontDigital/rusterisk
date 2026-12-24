/** What goes into the file, so that whoever finds it in a year knows what it is. */
export function recoveryCodesFile(account: string, codes: string[], site: string): string {
  return [
    `Recovery codes for ${account} at ${site}`,
    "",
    "Each code works once, in place of the code from your authenticator.",
    "Whoever has one of these and your password can sign in as you.",
    "",
    ...codes,
    "",
  ].join("\n");
}
