# The web pages

What people see when they open Rusterisk in a browser. React and TypeScript, built with Vite into plain files that the server sends itself. The server's rules for them are in [docs/ARCHITECTURE.md](../docs/ARCHITECTURE.md), under "Signing in".

```sh
npm ci
npm run lint     # Biome: formatting and rules. "npm run format" repairs what it can
npm run check    # types
npm test         # the logic, and what the pages show, with Node's own test runner
npm run build    # into dist/
npm run dev      # http://localhost:5173, with the server at http://localhost:8080
```

`npm run dev` needs a running server. The one that `compose.yaml` starts with `--profile server` cannot be reached from a browser, because its port is not published. Start the server from this repository with `RUSTERISK_URL=http://localhost:8080`, or set `RUSTERISK_DEV_SERVER` to its address, exactly as in its `RUSTERISK_URL`.

## Rules

- **Only files of our own.** The server sends a policy that blocks everything else: no script or style inside the page, no other sites, no `data:` addresses. The build is set up for that in `vite.config.ts`.
- **Few dependencies.** React shows the pages and `uqr` draws QR codes. Everything else is only for building and testing.
- **Secrets stay on the page.** Passwords, codes and keys are never put into the browser's storage, into an address or into a log. The key of a link from a mail comes in the address, and `src/pages/mail-link.tsx` takes it out before it shows anything.
- **Recordings stay out of the cache.** `src/ui/recording.tsx` fetches them with `no-store` and plays them from memory. Only one is there at a time, and it goes with the page. That is why the policy needs `media-src blob:` and nothing more.
- **Requests that nobody asked for** carry `background: true` in `src/api.ts`. Otherwise a page that is left open would keep its session going for ever.
- **What is shown once is never lost.** The password of a phone, a setup code and recovery codes go through `useShowOnce` in `src/ui/once.tsx`. They stay on the screen until someone says that they are safe.
- **Playing is not hearing.** A message counts as heard for someone with a link once there is sound. An administrator who plays one leaves it new, unless they say otherwise, because the person that it is for would miss it.
- **The first words of every page** say that these phones cannot call emergency services, until the server says that a phone line answers for every office. That includes pages that are loading or have a fault, and `test/notice.test.ts` checks them all.
- **Never say that calls work** when the page does not know. It knows only what the server said last. When there is something in the status that it cannot read, it says so.
- **Never say that something was done, or was not,** when the answer is not known. `knowsAllEndings` in `src/api.ts` tells the page that people see after a sign-out. A change names in `shownBy` what has to be loaded to see how it ended. Without that, a lost answer stays unknown.
- **The focus goes somewhere** when a button disappears that had it, because the keyboard and a screen reader would start again at the top. `src/ui/navigation.tsx` has the helpers for that.
- **Every error says what happened and what to do next**, in `src/errors.ts`. A test fails when the server has an error that is missing there.
- **The tests know what the server really answers.** A test of the server writes its answers into `server/tests/answers.json` and fails when they were different, so nobody edits that file by hand. `test/answers.ts` compares them with the types in `src/api.ts`, and `npm run check` fails when a name differs. It also fails for a name that the types do not know. What the pages leave out on purpose is listed there with the reason. The call engine behind these answers is a stand-in.

## Not seen yet

The tests cannot see a real browser, and nobody has looked at these there yet. Somebody has to, before the pages are given to an office:

- **The dialog with the password of a new phone, on a small screen and with a screen reader.** Is what it says about the call engine seen, and is it read out when it changes? It points to the notices at the top of the page. They are behind the dialog, and a screen reader does not reach them while it is open.
- **The real call engine, stopped and started again,** with a page open and with one that was just loaded. What is seen in the first 3 seconds, and does a short restart stay quiet?
- **A notice that comes and goes, with VoiceOver and with NVDA.** Only the new one should be read out, once, and with its button.
- **A laptop that wakes from sleep.** In some browsers, the clock that the pages use stops meanwhile. If the engine is gone at that moment, the page may show for up to 3 seconds what was so hours ago.
- **The band about emergency services with four notices below it, on a narrow phone.** How much of the page is left?

## Where things are

| Place | What |
|---|---|
| `src/*.ts` | The logic, without React, and its tests |
| `src/app.tsx`, `src/shell.tsx` | Who sees what, and what is around every page |
| `src/pages/` | One file for each page |
| `src/ui/` | What the pages share |
| `test/` | Tests that draw the pages in a stand-in for a browser, with a server that says what the test wants. They cannot see sizes, colours or how a real browser treats dialogs |
| `src/styles.css` | All of the design, with the colours at the top |
| `fonts/` | [Atkinson Hyperlegible](https://www.brailleinstitute.org/freefont/) Next and Mono, made for telling letters apart, under the [SIL Open Font License](public/licences/atkinson-hyperlegible-next.txt) |
