# Morneven personal agent on Ubuntu Server

This service runs Antigravity for the bot owner's private Telegram and Morneven conversations, and for declarative ZeroClaw agent schedules. Morneven DM content commands use a scoped MCP grant from the Morneven backend. Member conversations use a separately configured OpenAI API account with public web search.

## Install

1. Deploy the backend migration and website. In Bot Manager, open **Pair Runtime**, select ZeroClaw, and generate a pairing code for the existing runtime.
2. Use the [TypeScript runtime example](../../../morneven-backend/src/integrations/bot-runtime-example.ts) from the backend repository to exchange the code. Set `MORNEVEN_URL` to the backend's HTTPS origin and `MORNEVEN_BOT_TOKEN_FILE` to a private file. Run `node dist/src/integrations/bot-runtime-example.js pair`, enter the code over stdin, then save the resulting token file as `/etc/morneven-agent/bot-token` with root-only access. Select the paired runtime in Bot Manager, set the numeric Owner Telegram User ID, and activate the binding after configuration.
3. Create a system user `morneven-agy` with home `/var/lib/morneven-agy` and primary group `morneven-agent`. Copy this directory to `/opt/morneven-agent` with root ownership. The runtime workspace and its skill should be readable by `morneven-agy`.
4. Install the [official Antigravity CLI](https://antigravity.google/docs/get-started/) into `/var/lib/morneven-agy/.local/bin/agy`. Use the dedicated user's home for [SSH OAuth](https://antigravity.google/docs/install/#remote-ssh-oauth-flow) and trust `/opt/morneven-agent/workspace` on first use. Verify that `agy models` lists `gemini-4-hydrogen-low`. Copy `agy-settings.json` to the dedicated user's `~/.gemini/antigravity-cli/settings.json` with access restricted to that user. Test a headless run from the service account after restarting the login session to verify that its credential store remains available.
5. Create `/etc/morneven-agent/runner.env` with `MORNEVEN_URL=https://<backend-origin>` and `MORNEVEN_MEMBER_MODEL=<Responses model with web search>`. Save the owner's separate OpenAI API key in `/etc/morneven-agent/member-api-key` with root-only access. The member path uses the [Responses API web search tool](https://developers.openai.com/api/docs/guides/tools-web-search).
6. Install the supplied `.service` and `.timer` files in `/etc/systemd/system`. Install `journald.conf` as `/etc/systemd/journald@morneven-agent.conf.d/limits.conf`. Enable and start `morneven-agent.service` and `morneven-agent-clean.timer`. The cleanup timer trims conversations in this dedicated CLI profile and keeps the eight most recent sessions. Morneven chat history stays in PostgreSQL. See [Antigravity conversation cleanup](https://antigravity.google/docs/cli/conversations/#cleaning-saved-conversations).
7. In the personal ZeroClaw daemon set `MORNEVEN_AGENT_SOCKET=/run/morneven-agent/runner.sock` and grant its service account membership of `morneven-agent`. With Dokploy, mount `/run/morneven-agent` into only the personal ZeroClaw container and add the host group's numeric GID. This socket is local to the host. Trusted declarative `[cron.<alias>]` agent jobs use the runner and the existing scheduler delivery configuration.

## Images, files and video

With `MORNEVEN_MEDIA_DIR` set, the bridge also takes `image_url` and `file` parts. Each request gets its own folder below that directory, and Antigravity opens the files there with its viewing tool. The folder goes when the request ends. The copies that Antigravity keeps of opened files go when its worker closes: after 12 turns, 10 idle minutes, or a change of bot. Without the variable the bridge carries text only.

- ZeroClaw sends documents and videos only with `MORNEVEN_BRIDGE_FILES=1`, which its release image sets, because many other servers refuse `file` parts.
- Antigravity may read `/var/lib/morneven-media` and nothing else. Run `check_media.py` as the service account, with the service stopped, after each change to `agy-settings.json` and each Antigravity update. Every line must say `PASS`.
- Do not switch to `agy acp`. In that mode [files outside the workspace are read without asking](https://github.com/google-antigravity/antigravity-cli/issues/2459).

## Verify

- Send a private Telegram message from the configured ID, then send a message from another permitted account. The second request uses the separate API or returns a short unavailable message. In a Telegram group, address the bot explicitly.
- Open a bot DM in Chat Morneven. Send a normal message, then select **Kelola konten Morneven** for a content operation. Verify the resulting action and audit entry. Try the same request from a different account and from an ordinary Telegram conversation.
- Trigger a declarative cron agent job alongside normal chat. Check `systemctl status morneven-agent` and `journalctl --namespace=morneven-agent -u morneven-agent` for the restart, timeout, and memory behavior. Compare the SSL, DNS, and credential state after reboot with the SSH headless test. Enable the existing owner schedules after verifying delivery destinations.
- For rollback, remove the socket setting from ZeroClaw and stop the local service. Revoke the runtime connection in Bot Manager when retiring it. Keep the migrated database and use the legacy deployment until the personal pilot passes.
