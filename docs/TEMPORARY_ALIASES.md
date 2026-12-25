# Send from a temporary address

In a new message or reply, open **From → Create temporary alias…**. The app asks the Emayler service for a random address on your mailbox domain. Wait for the new address to appear in **From**, then check your signature and quoted text for personal details before sending.

Creating the address takes effect immediately, even if you discard the draft. **Temporary addresses have no automatic expiry by default.** Manage or disable them in Emayler webmail under **Inbox settings → Aliases**. Replies go to the mailbox that created the alias while it remains active.

## Which accounts qualify?

The menu requires a custom-domain Emayler mailbox using the standard IMAP and SMTP hosts with the mailbox address as both usernames. Your account needs mail client access, permission to manage that mailbox, a verified domain and permission to send. Shared @emayler.email addresses are excluded.

OpenMayl remembers aliases created on this installation for each mailbox. It does not import every identity in webmail. When replying to mail addressed to a known alias, check the selected sender before sending, especially after switching devices.

## If creation or sending fails

- **Retry** repeats the same creation request. Use it after a connection interruption to avoid creating a second address. **Cancel** leaves the previous sender selected.
- **Mailbox verification failed** means the provider declined authentication. Check your mailbox connection and reconnect if its password changed.
- **Expired or unavailable** means you need to select a valid sender. A provider-side change can also cause a previously saved address to be rejected at delivery. OpenMayl keeps the chosen address on queued messages and retries. It never substitutes your primary address for a failed alias.
- If delivery is uncertain, check Sent before sending another copy.

## What the provider receives

The native client authenticates over HTTPS using your saved mailbox credentials. It sends a unique request ID and, when available, the first recipient’s domain to label the alias. Creation sends no message body, subject, attachments or full recipient list. The provider can associate the alias with your mailbox.

To propose another provider, see the [contribution guide](../CONTRIBUTING.md#add-a-temporary-alias-provider).
