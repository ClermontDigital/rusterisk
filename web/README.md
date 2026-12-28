# The web pages

What people see when they open Rusterisk in a browser. React and TypeScript, built with Vite into plain files that the server sends itself. The server's rules for them are in [docs/ARCHITECTURE.md](../docs/ARCHITECTURE.md), under "Signing in".

```sh
npm ci
npm run lint     # Biome: formatting and rules. "npm run format" repairs what it can
npm run check    # types
npm test         # the logic, and what the pages show, with Node's own test runner
npm run build    # into dist/
node test/built.ts  # after the build: whether the server can send it, and its size
npm run dev      # http://localhost:5173, with the server at http://localhost:8080
```

`npm run dev` needs a running server. The one that `compose.yaml` starts with `--profile server` cannot be reached from a browser, because it has no port. Start the server from this repository with `RUSTERISK_DEV_LISTEN=127.0.0.1:8080`, `RUSTERISK_NAME=localhost` and `RUSTERISK_URL=http://localhost:8080`. For another port, set `RUSTERISK_DEV_SERVER` to its address, exactly as in its `RUSTERISK_URL`.

## Rules

- **Only files of our own.** The server sends a policy that blocks everything else: no script or style inside the page, no other sites, no `data:` addresses. The build is set up for that in `vite.config.ts`.
- **Few dependencies.** React shows the pages and `uqr` draws QR codes. Everything else is only for building and testing. `test/built.ts` fails when there is a fourth.
- **Small, above all for someone with a link from an email.** They wait for the first script before they can play a message, often on a phone. It has only what `src/app.tsx` imports: `/pair`, `/voicemail` and what they need. Everything for people who sign in is in a second script. `test/built.ts` has a limit for each. When the first reaches its limit, something in it has to move to the second. When the second does, the page that is opened least gets a script of its own, with `later` in `src/shell.tsx`. The page of one extension, and those for groups, lines, other systems, the activity and the account have one. What only the pages for lines ask the server for is in `src/line-api.ts`, for the same reason. What only such a page can say about an error comes with it, as in `src/line-errors.ts` and `src/systems.ts`. A new page is no reason to raise a limit.
- **Nothing about lines says that one works.** No page may say "ready" or "connected", show a tick, or weaken the first words of every page because somebody has entered a line. `test/lines.test.ts` looks for that.
- **A change that can cost money has two steps.** `useTwoSteps` in `src/ui/confirm.tsx` sends it without a confirmation first, so that a mistake shows at its field before anybody types a code. The second step says what is about to happen.
- **Secrets stay on the page.** Passwords, codes and keys are never put into the browser's storage, into an address or into a log. What somebody has typed into "Add a line" has no secret in it, and stays in `src/draft.ts` while the tab is open, for the same person only. The password of a line is only in the form itself, so it is gone when somebody leaves the page, and the browser is told that none that it has saved belongs there. The key of a link from an email comes in the address, and `src/pages/mail-link.tsx` takes it out before it shows anything.
- **Recordings stay out of the cache.** `src/ui/recording.tsx` fetches them with `no-store` and plays them from memory. Only one is there at a time, and it goes with the page. That is why the policy needs `media-src blob:` and nothing more.
- **Requests that nobody asked for** carry `background: true` in `src/api.ts`. Otherwise a page that is left open would keep its session going for ever. They are made only while the page is seen, with the helpers in `src/seen.ts`.
- **What is shown once is never lost.** The password of a phone, a setup code, recovery codes and the secret of a connection go through `useOnce` in `src/ui/once.tsx`. They stay on the screen until someone says that they are safe. When the session has ended, also while the server is silent, they are covered until someone asks to see them, because others may see the screen. The recovery codes at the end of setting up are an exception: the page learns of that session only when somebody comes back to the tab, and leaves them in the clear until then. Whoever comes next can also remove them without seeing them.
- **Playing is not hearing.** A message counts as heard for someone with a link once there is sound. An administrator who plays one leaves it new, unless they say otherwise, because the person that it is for would miss it.
- **The first words of every page** say that these phones cannot call emergency services, and that people have to call from a mobile phone. That includes pages that are loading or have a fault, and `test/notice.test.ts` checks them all. The words go only when the server says that a phone line answers for every office. On `/pair` and `/voicemail` they speak of the office's desk phones, because whoever opens those pages holds a phone that can call for help.
- **No page says yet that a mobile phone rings.** The call engine lets apps connect and says so in the status, as `engine_status.takes_apps`, but no app is published. `APPS` in `src/engine.ts` holds that in one place. Until the pages go by the status, no page may say that a mobile phone rings.
- **Never say that calls work** when the page does not know. It knows only what the server said last, and that counts for no longer than `TOO_OLD` in `src/status.ts`, and `LATE` more while an answer is due. When there is something in the status that it cannot read, it says so.
- **Never say that something was done, or was not,** when the answer is not known. `knowsAllEndings` in `src/api.ts` tells the page that people see after a sign-out. A change names in `shownBy` what has to be loaded to see how it ended. Without that, a lost answer stays unknown.
- **The focus goes somewhere** when something disappears that had it, because the keyboard and a screen reader would start again at the top. `src/ui/navigation.tsx` has the helpers for that.
- **Every error says what happened and what to do next**, in `src/errors.ts`. A test fails when the server has an error that is missing there. Nobody hears of a server that is busy only for a moment: `send` in `src/api.ts` asks again, also to change something, because the server has not begun with what it refuses for that. When it gives up, it says that a change was not done. After `too_slow` nobody knows, as after a lost answer. With `429` and `503` the server puts something off. That signs nobody out, and the name and the password that were typed stay. A code stays only when it can still be good: the six digits when the next try is a moment away, a recovery code also when that is about a minute away, and neither of them after anything else.
- **One word for one thing.** It is "email", and "try a call to another extension". `test/words.test.ts` has the words that no page may use.
- **The tests know what the server really answers.** A test of the server writes its answers into `server/tests/answers.json` and fails when they were different, so nobody edits that file by hand. `test/answers.ts` compares them with the types in `src/api.ts`, and `npm run check` fails when a name differs. It also fails for a name that the types do not know. What the pages leave out on purpose is listed there with the reason. A new route is not noticed by itself: it has to be added to `server/tests/http/answers.rs`. The call engine behind these answers is a stand-in.

## In a real browser

The job "Pages in a real browser" in `.github/workflows/test.yml` opens the built pages in Chrome, with the real server and the real call engine. `browser/pages.mjs` sets up an account, signs out and in, adds phones, copies a password, pairs a mobile phone, stops the engine and the server, stops the pages for 20 seconds as on a laptop that sleeps, shuts them as an update on trial does, plays a message, opens a link from an email, leaves out all activity but the calls to emergency numbers, and looks at every page 360 wide, in light and in dark, also with four notices. At the end it signs out while a password is shown. It also fails when the browser complains about anything, such as something that the policy blocks, and when a page puts anything into the browser's storage. Pictures of the pages are kept with each run, for somebody to look at.

Playwright drives the browser. It is in `browser/` with a lock of its own, so that the pages do not depend on it, and it downloads no browser. Two steps need commands that Chrome calls experimental. If Chrome does not have one of them any more, the run passes without that step, and says "NOT TRIED" on its page and in its log.

Some things need a person, and nobody has looked at them yet. Somebody has to, before the pages are given to an office:

- **The dialog with the password of a new phone, with a screen reader.** Is what it says about the call engine read out when it changes? The job checks only that the words change in a part of the page that asks for that. The dialog points to the notices at the top of the page, which are behind it and out of reach while it is open. Is that understood?
- **A notice that comes and goes, with VoiceOver and with NVDA.** Only the new one should be read out, once: a folded one with its title, and any other with all that it says and its button. The title of one that folds is a heading in a `<summary>`. Can one jump from title to title all the same? Is the text of one that somebody opens read once?
- **The notice about desk phones in two places, with VoiceOver and with NVDA.** Its title should be read out when it comes, and its list should not be read out again when only the addresses change. When one phone leaves the list and another comes, nothing is read out, because the title has only their number. Is that enough?
- **A real laptop that wakes from sleep.** The job stops the pages of Chrome for 20 seconds instead, and writes down how long they take then. What was so before should be gone after about 4 seconds, and "The Rusterisk server does not answer" about 3 seconds after the network is back. Is it so on a laptop, and how long does its network take?
- **The band about emergency services with four notices below it.** The pictures `notices-…` show it, 360 and 1280 wide. Only what is about help in an emergency is yellow. Does the band stand out, in light and in dark? Does everybody see that the other notices open?
- **Playing a message that somebody has left,** once the call engine takes them. The job plays one that it made itself.
- **All of it in Safari.** Firefox comes into the job together with calls in the browser, because people will talk in whatever browser they have. It has to be downloaded for that.

## Where things are

| Place | What |
|---|---|
| `src/*.ts` | The logic, without React, and its tests |
| `src/app.tsx`, `src/visitor.tsx`, `src/shell.tsx` | What every address begins with, who sees what, and what is around every page |
| `src/pages/` | One file for each page |
| `src/ui/` | What the pages share |
| `browser/` | What opens the built pages in Chrome |
| `test/` | Tests that draw the pages in a stand-in for a browser, with a server that says what the test wants. They cannot see sizes, colours or how a real browser treats dialogs |
| `src/styles.css` | All of the design, with the colours at the top |
| `fonts/` | [Atkinson Hyperlegible](https://www.brailleinstitute.org/freefont/) Next and Mono, made for telling letters apart, under the [SIL Open Font License](public/licences/atkinson-hyperlegible-next.txt) |
