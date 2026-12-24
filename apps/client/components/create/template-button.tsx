import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import React, { useState, useMemo, useDeferredValue, useCallback, startTransition } from 'react';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { FileText, Save, Trash2 } from 'lucide-react';
import { useTRPC } from '@/providers/query-provider';
import { useTemplates } from '@/hooks/use-templates';
import { Button } from '@/components/ui/button';
import { TRPCClientError } from '@trpc/client';
import { Input } from '@/components/ui/input';
import { Editor } from '@tiptap/react';
import { toast } from 'sonner';
import { m } from '@/paraglide/messages';

type RecipientField = 'to' | 'cc' | 'bcc';

type Template = {
  id: string;
  name: string;
  subject?: string | null;
  body?: string | null;
  to?: string[] | null;
  cc?: string[] | null;
  bcc?: string[] | null;
};

interface TemplateButtonProps {
  editor: Editor | null;
  subject: string;
  setSubject: (value: string) => void;
  to: string[];
  cc: string[];
  bcc: string[];
  setRecipients: (field: RecipientField, value: string[]) => void;
}

const TemplateButtonComponent: React.FC<TemplateButtonProps> = ({
  editor,
  subject,
  setSubject,
  to,
  cc,
  bcc,
  setRecipients,
}) => {
  const trpc = useTRPC();
  const queryClient = useQueryClient();
  const { data } = useTemplates();

  const templates: Template[] = data?.templates ?? [];

  const [menuOpen, setMenuOpen] = useState(false);
  const [isSaving, setIsSaving] = useState(false);
  const [saveDialogOpen, setSaveDialogOpen] = useState(false);
  const [templateName, setTemplateName] = useState('');
  const [search, setSearch] = useState('');

  const deferredSearch = useDeferredValue(search);

  const filteredTemplates = useMemo(() => {
    if (!deferredSearch.trim()) return templates;
    return templates.filter((t) => t.name.toLowerCase().includes(deferredSearch.toLowerCase()));
  }, [deferredSearch, templates]);

  const { mutateAsync: createTemplate } = useMutation(trpc.templates.create.mutationOptions());
  const { mutateAsync: deleteTemplateMutation } = useMutation(
    trpc.templates.delete.mutationOptions(),
  );

  const handleSaveTemplate = async () => {
    if (!editor) return;
    if (!templateName.trim()) {
      toast.error(m['common.toasts.provideTemplateName']());
      return;
    }

    setIsSaving(true);
    try {
      const newTemplate = await createTemplate({
        name: templateName.trim(),
        subject: subject || '',
        body: editor.getHTML(),
        to: to.length ? to : undefined,
        cc: cc.length ? cc : undefined,
        bcc: bcc.length ? bcc : undefined,
      });
      queryClient.setQueryData(trpc.templates.list.queryKey(), (old) => {
        if (!old?.templates) return old;
        return {
          templates: [newTemplate.template, ...old.templates],
        };
      });
      toast.success(m['common.toasts.templateSaved']());
      setTemplateName('');
      setSaveDialogOpen(false);
    } catch (error) {
      if (error instanceof TRPCClientError) {
        toast.error(error.message);
      } else {
        toast.error(m['common.toasts.failedToSaveTemplate']());
      }
    } finally {
      setIsSaving(false);
    }
  };

  const handleApplyTemplate = useCallback(
    (template: Template) => {
      if (!editor) return;
      startTransition(() => {
        if (template.subject) setSubject(template.subject);
        if (template.body) editor.commands.setContent(template.body, false);
        if (template.to) setRecipients('to', template.to);
        if (template.cc) setRecipients('cc', template.cc);
        if (template.bcc) setRecipients('bcc', template.bcc);
      });
    },
    [editor, setSubject, setRecipients],
  );

  const handleDeleteTemplate = useCallback(
    async (templateId: string) => {
      try {
        await deleteTemplateMutation({ id: templateId });
        await queryClient.invalidateQueries({
          queryKey: trpc.templates.list.queryKey(),
        });
        toast.success(m['common.toasts.templateDeleted']());
      } catch (err) {
        if (err instanceof TRPCClientError) {
          toast.error(err.message);
        } else {
          toast.error(m['common.toasts.failedToDeleteTemplate']());
        }
      }
    },
    [deleteTemplateMutation, queryClient, trpc.templates.list],
  );

  return (
    <>
      <DropdownMenu open={menuOpen} onOpenChange={setMenuOpen}>
        <DropdownMenuTrigger asChild>
          <Button size="icon" variant="ghost" className="text-muted-foreground size-9 rounded-full [&_svg]:size-[18px]" title={m['common.composer.templates']()} aria-label={m['common.composer.templates']()} disabled={isSaving}>
            <FileText />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent className="w-60" align="start" sideOffset={6}>
          <DropdownMenuItem
            onSelect={() => {
              setMenuOpen(false);
              setSaveDialogOpen(true);
            }}
            disabled={isSaving}
          >
            <Save /> {m['common.composer.templateSaveCurrent']()}
          </DropdownMenuItem>
          {templates.length > 0 ? (
            <DropdownMenuSub>
              <DropdownMenuSubTrigger>
                <FileText /> {m['common.composer.templateUse']()}
              </DropdownMenuSubTrigger>
              <DropdownMenuSubContent className="w-60">
                <div className="bg-popover sticky top-0 p-1">
                  <Input
                    placeholder={m['common.composer.templateSearch']()}
                    value={search}
                    onChange={(e) => setSearch(e.target.value)}
                    className="h-8 text-sm"
                    autoFocus
                  />
                </div>
                <div className="max-h-30 overflow-y-auto">
                  {filteredTemplates.map((t: Template) => (
                    <DropdownMenuItem
                      key={t.id}
                      className="flex items-center justify-between gap-2"
                      onClick={() => handleApplyTemplate(t)}
                    >
                      <span className="flex-1 truncate text-left">{t.name}</span>
                      <button
                        type="button"
                        aria-label={m['common.composer.templateDelete']({ name: t.name })}
                        className="text-muted-foreground hover:text-destructive p-0.5"
                        onClick={(e) => {
                          e.stopPropagation();
                          setMenuOpen(false);
                          toast(m['common.toasts.deleteTemplateTitle']({ name: t.name }), {
                            duration: 10000,
                            action: {
                              label: m['common.toasts.delete'](),
                              onClick: () => handleDeleteTemplate(t.id),
                            },
                            className: 'pointer-events-auto',
                            style: {
                              pointerEvents: 'auto',
                            },
                          });
                        }}
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </button>
                    </DropdownMenuItem>
                  ))}
                  {filteredTemplates.length === 0 && (
                    <div className="text-muted-foreground p-2 text-sm">{m['common.composer.templateNone']()}</div>
                  )}
                </div>
              </DropdownMenuSubContent>
            </DropdownMenuSub>
          ) : null}
        </DropdownMenuContent>
      </DropdownMenu>

      <Dialog open={saveDialogOpen} onOpenChange={setSaveDialogOpen}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{m['common.composer.templateSaveCurrent']()}</DialogTitle>
          </DialogHeader>
          <div className="space-y-2 py-4">
            <Input
              placeholder={m['common.composer.templateName']()}
              value={templateName}
              onChange={(e) => setTemplateName(e.target.value)}
              autoFocus
            />
          </div>
          <DialogFooter className="flex justify-end gap-2">
            <Button variant="ghost" size="sm" onClick={() => setSaveDialogOpen(false)}>
              {m['common.actions.cancel']()}
            </Button>
            <Button size="sm" onClick={handleSaveTemplate} disabled={isSaving}>
              {m['common.actions.save']()}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
};

export const TemplateButton = React.memo(TemplateButtonComponent);
