import { Building2, Cake, Ellipsis, Mail, NotebookText, Pencil, Phone, Plus, Trash2, UsersRound, X } from 'lucide-react';
import { useMemo, useRef, useState } from 'react';
import { Link } from 'react-router';
import { toast } from 'sonner';
import { ConfirmDelete } from '@/components/calendar/confirm-delete';
import { format, fromInput } from '@/components/calendar/dates';
import { saveProblem } from '@/components/calendar/save-problem';
import '@/components/calendar/calendar.css';
import { avatarFallbackClass } from '@/components/mail/mail-row-content';
import { ZenNavigation } from '@/components/mail/zen-navigation';
import { BimiAvatar } from '@/components/ui/bimi-avatar';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu';
import { TitlebarDragRegion } from '@/components/ui/titlebar-drag-region';
import { useTrafficLightInset } from '@/hooks/use-traffic-light-inset';
import { useOpenComposer } from '@/lib/compose-dock';
import { contactsIn, importContacts, saveContact, type Contact } from '@/lib/dav/calendar';
import { csvFile, fileText, vcfFile } from '@/lib/dav/contact-files';
import { CalendarError } from '@/lib/dav/ics';
import type { Collection } from '@/lib/dav/client';
import { removeItem, useDav } from '@/lib/dav/store';
import { saveBlob } from '@/lib/save-blob';
import { cn } from '@/lib/utils';
import { m } from '@/paraglide/messages';

export function ContactsPage() {
  const { ready, syncing, collections, servers, problems } = useDav();
  const contacts = useMemo(() => contactsIn(collections), [collections]);
  const books = collections.filter((c) => c.kind === 'contacts');
  const writable = books.filter((c) => !c.readOnly);
  const [query, setQuery] = useState('');
  const [open, setOpen] = useState<Contact | null>(null);
  const [form, setForm] = useState<{ editing: Contact | null } | null>(null);
  const [deleting, setDeleting] = useState<Contact | null>(null);
  const [target, setTarget] = useState<Collection | null>(null);
  const [choosing, setChoosing] = useState(false);
  const file = useRef<HTMLInputElement>(null);
  const compose = useOpenComposer();
  const inset = useTrafficLightInset();
  const q = query.trim().toLowerCase();
  const shown = q ? contacts.filter((c) => [c.name, c.address, c.organization, c.phone].some((v) => v?.toLowerCase().includes(q))) : contacts;
  const empty = ready && books.length === 0 && !(syncing && servers.length > 0);

  const remove = async (contact: Contact) => {
    try {
      await removeItem(contact.book, contact.item);
      toast.success(m['common.calendar.contactDeleted']());
    } catch (error) {
      toast.error(saveProblem(error));
    }
  };

  const chooseFile = (book: Collection) => {
    setTarget(book);
    setChoosing(false);
    file.current?.click();
  };
  const bringIn = async (book: Collection, chosen: File) => {
    const note = toast.loading(m['common.calendar.addingContacts']());
    try {
      const { added, skipped } = await importContacts(book, await fileText(chosen));
      toast.success(m['common.calendar.contactsAdded']({ count: added }), {
        id: note, description: skipped ? m['common.calendar.contactsSkipped']({ count: skipped }) : undefined,
      });
    } catch (error) {
      toast.error(error instanceof CalendarError ? m['common.calendar.badContacts']() : saveProblem(error), { id: note });
    }
  };

  return (
    <div className="cal cal-page">
      <input ref={file} type="file" accept=".vcf,.vcard,.csv,text/vcard,text/csv" className="hidden" onChange={(e) => {
        const chosen = e.target.files?.[0];
        e.target.value = '';
        if (chosen && target) void bringIn(target, chosen);
      }} />
      <TitlebarDragRegion className={cn('shrink-0', inset ? 'h-9' : 'h-3')} />
      <header className="flex h-11 shrink-0 items-center gap-2 px-6 max-md:px-4">
        <ZenNavigation />
        <h1 className="text-2xl font-semibold tracking-[-0.03em] max-md:sr-only">{m['common.calendar.contacts']()}</h1>
        <TitlebarDragRegion className="min-w-2 flex-1 self-stretch" />
        {books.length > 0 && (
          <DropdownMenu>
            <DropdownMenuTrigger asChild><button type="button" className="cal-icon" aria-label={m['common.app.more']()}><Ellipsis size={20} strokeWidth={1.8} /></button></DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              {writable.length > 0 && <DropdownMenuItem onSelect={() => (writable.length === 1 ? chooseFile(writable[0]!) : setChoosing(true))}>{m['common.calendar.importContacts']()}</DropdownMenuItem>}
              <DropdownMenuItem disabled={contacts.length === 0} onSelect={() => saveBlob(new Blob([vcfFile(contacts.map((c) => c.item.text))], { type: 'text/vcard' }), 'contacts.vcf')}>{m['common.calendar.exportVcard']()}</DropdownMenuItem>
              <DropdownMenuItem disabled={contacts.length === 0} onSelect={() => saveBlob(new Blob([csvFile(contacts)], { type: 'text/csv' }), 'contacts.csv')}>{m['common.calendar.exportCsv']()}</DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        )}
        {writable.length > 0 && <Button size="sm" className="h-10 max-md:w-10 max-md:px-0" aria-label={m['common.calendar.newContact']()} onClick={() => setForm({ editing: null })}><Plus strokeWidth={2} /><span className="max-md:hidden">{m['common.calendar.newContact']()}</span></Button>}
      </header>
      {empty ? (
        <div className="cal-empty">
          <UsersRound size={30} strokeWidth={1.5} aria-hidden="true" />
          <h2 className="text-xl font-semibold tracking-[-0.02em]">{m['common.calendar.emptyContacts']()}</h2>
          <p>{Object.values(problems).includes('soon') ? m['common.calendar.soon']() : m['common.calendar.emptyBody']()}</p>
          <Button asChild><Link to="/settings/calendars?from=/contacts">{m['common.calendar.setUp']()}</Link></Button>
        </div>
      ) : (
        <div className="min-h-0 flex-1 overflow-y-auto px-3 pb-8 max-md:px-1">
          <div className="mx-auto max-w-[720px]">
            <div className="px-3 py-3"><input type="search" className="cal-search w-full!" value={query} placeholder={m['common.calendar.searchContacts']()} aria-label={m['common.calendar.searchContacts']()} onChange={(e) => setQuery(e.target.value)} /></div>
            {shown.length === 0 && ready && <p className="cal-none px-4!">{q ? m['pages.settings.ui.noResults']() : m['common.calendar.noContacts']()}</p>}
            {shown.map((c) => (
              <button key={c.item.url} type="button" className="hover:bg-surface-hover flex w-full items-center gap-3.5 rounded-2xl px-3 py-2.5 text-left" onClick={() => setOpen(c)}>
                <BimiAvatar email={c.address ?? ''} name={c.name} className="size-10 shrink-0 rounded-full" fallbackClassName={avatarFallbackClass(c.address ?? c.name)} />
                <span className="min-w-0 flex-1">
                  <span className="block truncate font-semibold">{c.name || c.address}</span>
                  <span className="text-muted-foreground block truncate text-sm">{(c.name && c.address) || c.phone || c.organization}</span>
                </span>
              </button>
            ))}
          </div>
        </div>
      )}

      {open && (
        <Dialog open onOpenChange={(o) => !o && setOpen(null)}>
          <DialogContent aria-describedby={undefined} className="cal cal-dialog">
            <div className="cal-dialog-head">
              <DialogTitle className="cal-dialog-title">{open.name || open.address}</DialogTitle>
              <span className="cal-dialog-tools">
                {!open.book.readOnly && (
                  <>
                    <button type="button" className="cal-icon" aria-label={m['common.calendar.editContact']()} onClick={() => { setForm({ editing: open }); setOpen(null); }}><Pencil size={18} strokeWidth={1.8} /></button>
                    <button type="button" className="cal-icon" aria-label={m['common.calendar.deleteContact']()} onClick={() => { setDeleting(open); setOpen(null); }}><Trash2 size={18} strokeWidth={1.8} /></button>
                  </>
                )}
                <button type="button" className="cal-icon" aria-label={m['common.actions.close']()} onClick={() => setOpen(null)}><X size={20} strokeWidth={1.8} /></button>
              </span>
            </div>
            {([[Mail, open.address], [Phone, open.phone], [Building2, open.organization], [Cake, birthdayText(open.birthday)], [NotebookText, open.notes]] as const).map(([Icon, text], i) => text ? (
              <div key={i} className="cal-row"><Icon size={18} strokeWidth={1.8} aria-hidden="true" /><p className="cal-notes select-text">{text}</p></div>
            ) : null)}
            {open.address && <div className="cal-actions"><Button onClick={() => { compose({ initialTo: open.address! }); setOpen(null); }}>{m['common.calendar.writeMail']()}</Button></div>}
          </DialogContent>
        </Dialog>
      )}
      {choosing && <ChooseBook books={writable} onClose={() => setChoosing(false)} onChoose={chooseFile} />}
      {form && <ContactForm books={writable} editing={form.editing} onClose={() => setForm(null)} />}
      {deleting && <ConfirmDelete title={m['common.calendar.deleteContactTitle']()} body={deleting.name || deleting.address || ''} onClose={() => setDeleting(null)} onConfirm={() => void remove(deleting)} />}
    </div>
  );
}

function ChooseBook({ books, onClose, onChoose }: { books: Collection[]; onClose: () => void; onChoose: (book: Collection) => void }) {
  const [url, setUrl] = useState(books[0]!.url);
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent aria-describedby={undefined} className="cal max-w-[400px]">
        <DialogTitle>{m['common.calendar.importContacts']()}</DialogTitle>
        <div className="mt-4" role="radiogroup" aria-label={m['common.calendar.addressBook']()}>
          {books.map((b) => (
            <label key={b.url} className="cal-pick">
              <input type="radio" name="address-book" checked={b.url === url} onChange={() => setUrl(b.url)} />
              <span className="min-w-0 truncate">{b.name}</span>
            </label>
          ))}
        </div>
        <div className="cal-actions"><Button onClick={() => onChoose(books.find((b) => b.url === url) ?? books[0]!)}>{m['common.calendar.chooseFile']()}</Button></div>
      </DialogContent>
    </Dialog>
  );
}

function birthdayText(birthday: string | null): string {
  const d = birthday ? fromInput(birthday) : null;
  return d ? format(d, { dateStyle: 'long' }) : birthday ?? '';
}

function ContactForm({ books, editing, onClose }: { books: Collection[]; editing: Contact | null; onClose: () => void }) {
  const [url, setUrl] = useState(editing?.book.url ?? books[0]!.url);
  const [value, setValue] = useState({
    name: editing?.name ?? '', address: editing?.address ?? '', phone: editing?.phone ?? '', organization: editing?.organization ?? '', birthday: editing?.birthday ?? '', notes: editing?.notes ?? '',
  });
  const [problem, setProblem] = useState('');
  const [saving, setSaving] = useState(false);
  const save = async () => {
    const v = Object.fromEntries(Object.entries(value).map(([k, t]) => [k, t.trim()])) as typeof value;
    if (!v.name && !v.address) return setProblem(m['common.calendar.nameNeeded']());
    if (v.address && !/^[^\s@]+@[^\s@]+$/.test(v.address)) return setProblem(m['common.calendar.badAddress']());
    setProblem('');
    setSaving(true);
    try {
      await saveContact(books.find((b) => b.url === url) ?? books[0]!, editing, { ...v, address: v.address || null, birthday: v.birthday || null });
      toast.success(m['common.calendar.contactSaved']());
      onClose();
    } catch (error) {
      setProblem(saveProblem(error));
      setSaving(false);
    }
  };
  const fields = [
    ['address', 'email', Mail, m['common.calendar.email']()], ['phone', 'tel', Phone, m['common.calendar.phone']()],
    ['organization', 'text', Building2, m['common.calendar.organization']()], ['birthday', 'date', Cake, m['common.calendar.birthday']()],
  ] as const;
  const set = (key: keyof typeof value) => (e: { target: { value: string } }) => setValue({ ...value, [key]: e.target.value });
  return (
    <Dialog open onOpenChange={(o) => !o && !saving && onClose()}>
      <DialogContent aria-describedby={undefined} className="cal cal-dialog" onInteractOutside={(e) => e.preventDefault()}>
        <DialogTitle className="sr-only">{editing ? m['common.calendar.editContact']() : m['common.calendar.newContact']()}</DialogTitle>
        <form noValidate onSubmit={(e) => { e.preventDefault(); void save(); }}>
          <div className="cal-dialog-head">
            <input autoFocus className="cal-title-input" value={value.name} placeholder={m['pages.settings.ai.colName']()} aria-label={m['pages.settings.ai.colName']()} onChange={set('name')} />
            <span className="cal-dialog-tools"><button type="button" className="cal-icon" aria-label={m['common.actions.close']()} disabled={saving} onClick={onClose}><X size={20} strokeWidth={1.8} /></button></span>
          </div>
          {!editing && books.length > 1 && (
            <div className="cal-row"><UsersRound size={18} strokeWidth={1.8} aria-hidden="true" />
              <select className="cal-in" aria-label={m['common.calendar.addressBook']()} value={url} onChange={(e) => setUrl(e.target.value)}>{books.map((b) => <option key={b.url} value={b.url}>{b.name}</option>)}</select>
            </div>
          )}
          {fields.map(([key, type, Icon, label]) => (
            <div key={key} className="cal-row"><Icon size={18} strokeWidth={1.8} aria-hidden="true" />
              <input className="cal-in" type={type} value={value[key]} placeholder={label} aria-label={label} title={label} autoComplete="off" onChange={set(key)} />
            </div>
          ))}
          <div className="cal-row"><NotebookText size={18} strokeWidth={1.8} aria-hidden="true" />
            <textarea className="cal-in" rows={2} value={value.notes} placeholder={m['common.calendar.addNotes']()} aria-label={m['common.calendar.addNotes']()} onChange={set('notes')} />
          </div>
          {problem && <p className="cal-problem" role="alert">{problem}</p>}
          <div className="cal-actions"><Button type="submit" disabled={saving}>{saving ? m['common.actions.saving']() : m['common.actions.save']()}</Button></div>
        </form>
      </DialogContent>
    </Dialog>
  );
}
