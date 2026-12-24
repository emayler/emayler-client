export type SenderChoice = {
  email: string;
  primary?: boolean;
  aliasProvider?: string;
  accountId?: string;
  expiresAt?: number | null;
};

export function senderProblem(address: string, choices: SenderChoice[], now = Date.now()) {
  if (!choices.length) return 'Sender addresses are unavailable.';
  if (!address) return 'Choose a From address.';
  const match = choices.find((item) => item.email.toLowerCase() === address.toLowerCase());
  if (!match) return 'This sender is unavailable. Choose another From address.';
  if (match.expiresAt != null && match.expiresAt <= now)
    return 'This alias has expired. Choose another From address.';
  return null;
}

export function preferredSender(preference: string | undefined, choices: SenderChoice[] = []) {
  const valid = choices.filter((a) => a.expiresAt == null || a.expiresAt > Date.now());
  return (valid.find(a => a.email.toLowerCase() === preference?.toLowerCase()) ??
    valid.find(a => a.primary) ?? valid[0])?.email ?? '';
}
