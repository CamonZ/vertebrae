# Registration after reconnecting

[RegistrationRetry.tla](RegistrationRetry.tla) describes when machine setup registers this computer on its own while the user saves tokens for one backend URL. From the repository root:

```sh
scripts/check-registration-retry-tla.sh
cd crates/gui && bun run test src/machineSetup/registrationRetry.model.test.tsx
```

The script checks the model, a negative control for each guard, and the committed traces with everystate. The test runs `useMachineSetup` with only the daemon commands replaced. It generates orders of failures, reconnects and answers with Hegel, and fails if production stops matching a committed [trace](traces). Run it with `-u` to record an intended change, then run the script.

| Action | Production |
| --- | --- |
| Connect, Save, SaveFails | The connect form sends a token. `saveSacrumSettings` stores it or fails. |
| Check | `localDaemonStatus` answers the check that follows a save or an outdated registration |
| Attempt | `useRunOnce` starts `registerLocalDaemon` |
| TryAgain | The user asks for another registration after a failure |
| Accept, Reject | `registerLocalDaemon` succeeds or fails for the token it was sent with |

| Invariant | Meaning | Guard removed by its control |
| --- | --- | --- |
| AtMostOne | A saved token starts at most one automatic attempt | `Compare`: saving the same token again is not a new token |
| Retried | An unregistered computer has used the attempt its token allows | `Track`: a new token allows an attempt |
| NotNeedless | An account that already owns this computer is not registered again | `Hold`: an attempt waits for the check after a save |
| Honest | A computer shown as registered is registered with the saved token | `Recheck`: an answer for a replaced token is checked again |

[The counterexample](counterexamples/token-replaced-while-registering.jsonl) was recorded from production without the `Recheck` guard. It shows the old account's registration as ready for the new token, and the script requires it to be rejected.

## Bounds and assumptions

- Two tokens, each for its own account, and three changes of token at one URL.
- A check reflects everything saved and registered before it answers.
- The page only knows tokens entered since it opened. Typing the token that was already saved counts as new once.
- Leaving the page forgets its attempts, as before. A registration that outlives the page is not compared with tokens saved after returning.
- Changes of URL, failed checks and setting up a local backend are outside the model.
