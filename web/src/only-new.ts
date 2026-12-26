/** What somebody has changed. Somebody else may have changed the rest since this was opened. */
export function onlyNew<T extends object>(now: T, before: T): Partial<T> {
  const isNew = ([name, value]: [string, unknown]) =>
    JSON.stringify(value) !== JSON.stringify(before[name as keyof T]);
  return Object.fromEntries(Object.entries(now).filter(isNew)) as Partial<T>;
}
