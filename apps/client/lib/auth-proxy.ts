import { getSession } from './local-session';

export const authProxy = {
  api: {
    getSession: async (_args?: { headers?: Headers }) => getSession(),
  },
};
