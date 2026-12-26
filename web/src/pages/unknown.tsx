import { Link, PageTitle } from "../ui/navigation.tsx";

export function UnknownPage() {
  return (
    <>
      <PageTitle title="There is no such page" />
      <p>
        The address may have been typed wrong. <Link href="/">Go to the extensions</Link>
      </p>
    </>
  );
}
