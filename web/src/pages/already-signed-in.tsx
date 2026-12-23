import { api } from "../api.ts";
import { Button, FormError } from "../ui/form.tsx";
import { FrontPage } from "../ui/front-page.tsx";
import { useAction } from "../ui/hooks.ts";
import { Link, PageTitle } from "../ui/navigation.tsx";

/** The setup page, opened by someone who has an account. */
export function AlreadySignedIn({ name, onSignedOut }: { name: string; onSignedOut: () => void }) {
  const signOut = useAction(async () => {
    await api.signOut();
    onSignedOut();
  });
  return (
    <FrontPage>
      <PageTitle title="You are signed in" />
      <p>
        You are signed in as <strong>{name}</strong>. A setup code is for making another account. To
        use one in this browser, sign out first.
      </p>
      <FormError error={signOut.error} />
      <div className="buttons">
        <Button look="main" onClick={() => signOut.submit()}>
          Sign out
        </Button>
      </div>
      <p>
        <Link href="/">Go to the extensions</Link>
      </p>
    </FrontPage>
  );
}
