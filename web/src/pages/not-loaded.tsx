import { Button } from "../ui/form.tsx";
import { PageTitle } from "../ui/navigation.tsx";

/** For a page whose script did not come, because of the network or after an update of the server. */
export function NotLoadedPage() {
  return (
    <>
      <PageTitle title="This page did not load" />
      <p>Check your network connection, and load the page again.</p>
      <div className="buttons">
        <Button look="main" onClick={() => location.reload()}>
          Load the page again
        </Button>
      </div>
    </>
  );
}
