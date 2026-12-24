import { contactsIn } from '@/lib/dav/calendar';
import { davState } from '@/lib/dav/store';
import { knownPeople, splitAddresses, suggestPeople, type Person } from '@/lib/known-people';
import { useQueryClient } from '@tanstack/react-query';
import { m } from '@/paraglide/messages';
import { useState, type Ref } from 'react';
import { cn } from '@/lib/utils';
import { toast } from 'sonner';
import { X } from 'lucide-react';

const ADDRESS = '[a-zA-Z0-9._+-]+@[a-zA-Z0-9.-]+\\.[a-zA-Z]{2,}';
// test@example.com, or: Name <test@example.com>
const VALID = new RegExp(`^(${ADDRESS}|.+\\s*<\\s*${ADDRESS}\\s*>)$`);
export const isValidEmail = (email: string) => VALID.test(email);

/** One To, Cc or Bcc row: chips, an input that turns text into chips, and people you know. */
export function RecipientField({
  id,
  label,
  value,
  onChange,
  labelFor,
  inputRef,
  bare = false,
  children,
}: {
  id: string;
  label: string;
  value: string[];
  onChange: (emails: string[]) => void;
  labelFor: (email: string) => string;
  inputRef?: Ref<HTMLInputElement>;
  /** Outside the composer: the label is only read aloud and shown while empty. */
  bare?: boolean;
  children?: React.ReactNode;
}) {
  const queryClient = useQueryClient();
  const [text, setText] = useState('');
  const [people, setPeople] = useState<Person[]>([]);
  const [active, setActive] = useState(0);
  const [closed, setClosed] = useState(false);
  const suggestions = closed ? [] : suggestPeople(people, text, value);
  const picked = suggestions[Math.min(active, suggestions.length - 1)];

  const reset = () => {
    setText('');
    setActive(0);
  };

  /** Adds every valid address and leaves the rest in the input to be corrected. */
  const add = (emails: string[]) => {
    const next = [...value];
    const invalid: string[] = [];
    let repeated = false;
    for (const email of emails) {
      if (!isValidEmail(email)) invalid.push(email);
      else if (next.some((known) => known.toLowerCase() === email.toLowerCase())) repeated = true;
      else next.push(email);
    }
    if (next.length > value.length) onChange(next);
    setText(invalid.join(', '));
    setActive(0);
    if (invalid.length === 1) toast.error(m['common.composer.invalidEmailSingular']({ list: invalid[0]! }));
    else if (invalid.length) toast.error(m['common.composer.invalidEmailPlural']({ list: invalid.join(', ') }));
    else if (repeated && next.length === value.length) toast.error(m['common.composer.emailAlreadyInList']());
  };

  const pick = (person: Person) => {
    onChange([...value, person.email]);
    reset();
  };

  return (
    <div id={`composer-${id}`} className="relative flex items-start">
      <label htmlFor={`composer-${id}-input`} className={bare ? 'sr-only' : 'text-muted-foreground w-16 shrink-0 text-[15px] leading-9'}>
        {label}
      </label>
      <div className="flex max-h-32 min-w-0 flex-1 flex-wrap items-center gap-1.5 overflow-y-auto">
        {value.map((email) => (
          <span
            key={email}
            title={email}
            className="bg-selected-row inline-flex h-9 max-w-full min-w-0 items-center gap-1 rounded-full pr-1 pl-3.5 text-[15px] font-medium"
          >
            <span className="truncate">{labelFor(email)}</span>
            <button
              type="button"
              aria-label={m['common.composer.removeRecipient']({ email })}
              className="text-muted-foreground hover:bg-accent hover:text-foreground flex size-7 shrink-0 items-center justify-center rounded-full"
              onClick={() => onChange(value.filter((known) => known !== email))}
            >
              <X className="size-3.5" />
            </button>
          </span>
        ))}
        <input
          ref={inputRef}
          id={`composer-${id}-input`}
          className="placeholder:text-muted-foreground h-9 min-w-24 flex-1 bg-transparent text-[15px] outline-none"
          placeholder={value.length ? '' : bare ? label : m['common.composer.addRecipientHint']()}
          autoComplete="off"
          autoCapitalize="none"
          spellCheck={false}
          role="combobox"
          aria-expanded={suggestions.length > 0}
          aria-controls={`composer-${id}-people`}
          value={text}
          onFocus={() => {
            // Saved contacts come first, under the name they were saved with.
            const saved = contactsIn(davState().collections).flatMap((c) => (c.address ? [{ email: c.address, name: c.name }] : []));
            const have = new Set(saved.map((p) => p.email.toLowerCase()));
            setPeople([...saved, ...knownPeople(queryClient).filter((p) => !have.has(p.email.toLowerCase()))]);
            setClosed(false);
          }}
          onChange={(event) => {
            setText(event.target.value);
            setActive(0);
            setClosed(false);
          }}
          onPaste={(event) => {
            const emails = splitAddresses(event.clipboardData.getData('text'));
            if (!emails.some(isValidEmail)) return;
            event.preventDefault();
            add(emails);
          }}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing) return;
            const typed = text.trim().replace(/[,;]$/, '');
            if ((event.key === 'ArrowDown' || event.key === 'ArrowUp') && suggestions.length) {
              event.preventDefault();
              const step = event.key === 'ArrowDown' ? 1 : suggestions.length - 1;
              setActive((active + step) % suggestions.length);
            } else if (event.key === 'Escape' && suggestions.length) {
              event.preventDefault();
              event.stopPropagation();
              setClosed(true);
            } else if (event.key === 'Backspace' && !text && value.length) {
              onChange(value.slice(0, -1));
            } else if (event.metaKey || event.ctrlKey || !typed) {
              return;
            } else if (event.key === 'Enter' || (event.key === 'Tab' && !event.shiftKey)) {
              event.preventDefault();
              // A finished address wins over a longer one it happens to start.
              if (picked && (active > 0 || !isValidEmail(typed))) pick(picked);
              else add([typed]);
            } else if ([' ', ',', ';'].includes(event.key) && isValidEmail(typed)) {
              event.preventDefault();
              add([typed]);
            }
          }}
          onBlur={() => {
            setClosed(true);
            if (text.trim()) add(splitAddresses(text));
          }}
        />
      </div>
      {children}
      {suggestions.length > 0 && (
        <ul
          id={`composer-${id}-people`}
          role="listbox"
          className={cn(
            'bg-popover text-popover-foreground absolute top-full z-popover mt-1 w-80 rounded-2xl p-1.5 shadow-lg',
            bare ? 'left-0 max-w-full' : 'left-16 max-w-[calc(100%-4rem)]',
          )}
        >
          {suggestions.map((person) => (
            <li key={person.email} role="option" aria-selected={person === picked}>
              <button
                type="button"
                tabIndex={-1}
                className={cn(
                  'hover:bg-accent flex w-full flex-col rounded-xl px-3 py-2 text-left',
                  person === picked && 'bg-accent',
                )}
                onMouseDown={(event) => {
                  event.preventDefault();
                  pick(person);
                }}
              >
                <span className="truncate text-[15px] font-medium">{person.name ?? person.email}</span>
                {person.name && <span className="text-muted-foreground truncate text-sm">{person.email}</span>}
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
