import { describe, expect, it, vi } from 'vitest';
import { QueryClient, type QueryClient as QC } from '@tanstack/react-query';
import { invalidateDraftDeletedQueries } from '@/hooks/draft-invalidation';

const baseKeys = {
  lists: ['mail', 'listThreads'],
  counts: ['mail', 'count'],
  draftLists: ['drafts', 'list'],
};

describe('invalidateDraftDeletedQueries', () => {
  it('invalidates folder lists, counts, drafts list and draft details (the send set + detail)', async () => {
    const invalidateQueries = vi.fn(async () => undefined);
    const queryClient = { invalidateQueries } as unknown as QC;

    await invalidateDraftDeletedQueries(queryClient, {
      ...baseKeys,
      draftDetails: ['drafts', 'get'],
    });

    expect(invalidateQueries).toHaveBeenCalledTimes(4);
    expect(invalidateQueries).toHaveBeenCalledWith({ queryKey: ['mail', 'listThreads'] });
    expect(invalidateQueries).toHaveBeenCalledWith({ queryKey: ['mail', 'count'] });
    expect(invalidateQueries).toHaveBeenCalledWith({ queryKey: ['drafts', 'list'] });
    expect(invalidateQueries).toHaveBeenCalledWith(
      expect.objectContaining({ queryKey: ['drafts', 'get'] }),
    );
  });

  it('omits draft details when no detail key is given', async () => {
    const invalidateQueries = vi.fn(async () => undefined);
    const queryClient = { invalidateQueries } as unknown as QC;

    await invalidateDraftDeletedQueries(queryClient, baseKeys);

    expect(invalidateQueries).toHaveBeenCalledTimes(3);
  });

  describe('with a deleted draft', () => {
    const detailKey = (id: string) => ['drafts', 'get', { id }];
    const forThreadKey = (id: string) => ['drafts', 'forThread', { threadId: id }];

    const seeded = () => {
      const queryClient = new QueryClient();
      queryClient.setQueryData(detailKey('gone'), { id: 'gone' });
      queryClient.setQueryData(detailKey('other'), { id: 'other' });
      queryClient.setQueryData(forThreadKey('gone'), []);
      queryClient.setQueryData(forThreadKey('t-1'), [{ draftId: 'other', messageId: 'other' }]);
      return queryClient;
    };

    it('removes the deleted draft instead of refetching it, and still refreshes the others', async () => {
      const queryClient = seeded();
      // Something still observes the deleted draft's detail query (the open composer).
      const refetch = vi.fn(async () => {
        throw new Error('draft not found');
      });
      queryClient.setQueryDefaults(detailKey('gone'), { queryFn: refetch });
      const watcher = queryClient.getQueryCache().find({ queryKey: detailKey('gone') })!;
      const invalidated: string[] = [];
      const original = queryClient.invalidateQueries.bind(queryClient);
      vi.spyOn(queryClient, 'invalidateQueries').mockImplementation(async (filters) => {
        const matches = queryClient.getQueryCache().findAll(filters);
        for (const q of matches) invalidated.push(JSON.stringify(q.queryKey));
        return original({ ...filters, refetchType: 'none' });
      });

      await invalidateDraftDeletedQueries(queryClient, {
        ...baseKeys,
        draftDetails: ['drafts', 'get'],
        deleted: { ids: ['gone'], detailKey, forThreadKey },
      });

      expect(queryClient.getQueryData(detailKey('gone'))).toBeUndefined();
      expect(queryClient.getQueryCache().find({ queryKey: detailKey('gone') })).toBeUndefined();
      expect(queryClient.getQueryCache().find({ queryKey: forThreadKey('gone') })).toBeUndefined();
      expect(refetch).not.toHaveBeenCalled();
      expect(watcher).toBeDefined();
      // The other draft's detail is still invalidated; the deleted one never is.
      expect(invalidated).toContain(JSON.stringify(detailKey('other')));
      expect(invalidated).not.toContain(JSON.stringify(detailKey('gone')));
      // Unrelated forThread results are untouched.
      expect(queryClient.getQueryData(forThreadKey('t-1'))).toEqual([
        { draftId: 'other', messageId: 'other' },
      ]);
    });

    it('ignores empty ids', async () => {
      const queryClient = seeded();
      await invalidateDraftDeletedQueries(queryClient, {
        ...baseKeys,
        deleted: { ids: [''], detailKey, forThreadKey },
      });
      expect(queryClient.getQueryData(detailKey('other'))).toBeDefined();
    });
  });
});
