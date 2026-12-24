import { differenceInCalendarDays, differenceInCalendarMonths, isSameDay } from 'date-fns';
import { toZonedTime } from 'date-fns-tz';
import { getMailTimezone } from './timezones';
import { formatInTimeZone } from 'date-fns-tz';
import { MAX_URL_LENGTH } from './constants';
import { clsx, type ClassValue } from 'clsx';
import { twMerge } from 'tailwind-merge';
import LZString from 'lz-string';

export const FOLDERS = {
  SPAM: 'spam',
  INBOX: 'inbox',
  ARCHIVE: 'archive',
  BIN: 'bin',
  DRAFT: 'draft',
  SENT: 'sent',
  SNOOZED: 'snoozed',
  STARRED: 'starred',
  SCHEDULED: 'scheduled',
} as const;

export const LABELS = {
  SPAM: 'SPAM',
  INBOX: 'INBOX',
  UNREAD: 'UNREAD',
  IMPORTANT: 'IMPORTANT',
  SENT: 'SENT',
  TRASH: 'TRASH',
  SNOOZED: 'SNOOZED',
} as const;

export const FOLDER_NAMES = [
  'inbox',
  'spam',
  'bin',
  'unread',
  'starred',
  'important',
  'sent',
  'draft',
  'snoozed',
];

export const FOLDER_TAGS: Record<string, string[]> = {
  [FOLDERS.SPAM]: [LABELS.SPAM],
  [FOLDERS.INBOX]: [LABELS.INBOX],
  [FOLDERS.ARCHIVE]: [],
  [FOLDERS.SENT]: [LABELS.SENT],
  [FOLDERS.BIN]: [LABELS.TRASH],
  [FOLDERS.SNOOZED]: [LABELS.SNOOZED],
};

export const getFolderTags = (folder: string): string[] => {
  return FOLDER_TAGS[folder] || [];
};

export const cn = (...inputs: ClassValue[]) => twMerge(clsx(inputs));

export const compressText = (text: string): string => {
  const compressed = LZString.compressToEncodedURIComponent(text);
  return compressed.slice(0, MAX_URL_LENGTH);
};

export const decompressText = (compressed: string): string => {
  return LZString.decompressFromEncodedURIComponent(compressed) || '';
};

export const getCookie = (key: string): string | null => {
  const cookies = Object.fromEntries(
    document.cookie.split('; ').map((v) => v.split(/=(.*)/s).map(decodeURIComponent)),
  );
  return cookies?.[key] ?? null;
};

export const parseAndValidateDate = (dateString: string): Date | null => {
  try {
    // Handle empty input
    if (!dateString) {
      return null;
    }

    // Parse the date string to a Date object
    const dateObj = new Date(dateString);

    // Check if the date is valid
    if (isNaN(dateObj.getTime())) {
      console.error('Invalid date', dateString);
      return null;
    }

    return dateObj;
  } catch (error) {
    console.error('Error parsing date', error);
    return null;
  }
};

/**
 * Helper function to determine if a separate time display is needed
 * Returns false for emails from today or within last 12 hours since formatDate already shows time for these
 */
export const shouldShowSeparateTime = (dateString: string | undefined): boolean => {
  if (!dateString) return false;

  const dateObj = parseAndValidateDate(dateString);
  if (!dateObj) return false;

  const now = new Date();

  // Don't show separate time if email is from today
  if (isSameDay(toZonedTime(dateObj, getMailTimezone()), toZonedTime(now, getMailTimezone()))) return false;

  // Don't show separate time if email is within the last 12 hours
  const hoursDifference = (now.getTime() - dateObj.getTime()) / (1000 * 60 * 60);
  if (hoursDifference <= 12) return false;

  // Show separate time for older emails
  return true;
};

/**
 * Formats any instant in the user's mail timezone (Settings → General) using
 * the app locale. Every visible timestamp should go through this or
 * formatDate/formatTime so the Timezone setting applies everywhere.
 */
export function formatInMailTimezone(
  input: string | number | Date | undefined | null,
  options: Intl.DateTimeFormatOptions,
  timezone: string = getMailTimezone(),
): string {
  if (input === undefined || input === null || input === '') return '';
  const date = input instanceof Date ? input : new Date(input);
  if (Number.isNaN(date.getTime())) return '';
  try {
    return new Intl.DateTimeFormat(undefined, { ...options, timeZone: timezone }).format(date);
  } catch (error) {
    console.error('Error formatting date', error);
    return '';
  }
}

/** "Jan 5, 2026, 3:04 PM" style date + time. */
export const formatDateTime = (
  input: string | number | Date | undefined | null,
  timezone?: string,
) => formatInMailTimezone(input, { dateStyle: 'medium', timeStyle: 'short' }, timezone);

/** Like formatDateTime, with seconds (message headers and print). */
export const formatDateTimeFull = (
  input: string | number | Date | undefined | null,
  timezone?: string,
) => formatInMailTimezone(input, { dateStyle: 'medium', timeStyle: 'medium' }, timezone);

/** "3:04 PM" */
export const formatClock = (input: string | number | Date | undefined | null, timezone?: string) =>
  formatInMailTimezone(input, { hour: 'numeric', minute: '2-digit' }, timezone);

/** "Monday, January 5" */
export const formatLongDay = (input: string | number | Date | undefined | null, timezone?: string) =>
  formatInMailTimezone(input, { weekday: 'long', month: 'long', day: 'numeric' }, timezone);

/** "Jan 5" */
export const formatShortDay = (input: string | number | Date | undefined | null, timezone?: string) =>
  formatInMailTimezone(input, { month: 'short', day: 'numeric' }, timezone);

/**
 * Formats a date with different formatting logic based on parameters
 * Overloaded to handle both mail date formatting and notes date formatting
 */
export function formatDate(dateInput: string | Date | number): string {
  if (typeof dateInput === 'number') {
    dateInput = new Date(dateInput).toISOString();
  }

  // Notes formatting logic (when date is a Date object)
  if (dateInput instanceof Date) {
    return formatInMailTimezone(dateInput, {
      year: 'numeric',
      month: 'short',
      day: 'numeric',
      hour: '2-digit',
      minute: '2-digit',
    });
  }

  // Original mail formatting logic
  const dateObj = parseAndValidateDate(dateInput as string);
  if (!dateObj) {
    return '';
  }

  try {
    const timezone = getMailTimezone();
    const now = new Date();

    // If it's today, always show the time
    if (isSameDay(toZonedTime(dateObj, getMailTimezone()), toZonedTime(now, getMailTimezone()))) {
      return formatInTimeZone(dateObj, timezone, 'h:mm a');
    }

    // Calculate hours difference between now and the email date
    const hoursDifference = (now.getTime() - dateObj.getTime()) / (1000 * 60 * 60);

    // If it's not today but within the last 12 hours, show the time
    if (hoursDifference <= 12) {
      return formatInTimeZone(dateObj, timezone, 'h:mm a');
    }

    // If it's this month or last month, show the month and day
    if ([0, 1].includes(differenceInCalendarMonths(toZonedTime(now, timezone), toZonedTime(dateObj, timezone)))) {
      return formatInTimeZone(dateObj, timezone, 'MMM dd');
    }

    // Otherwise show the date in MM/DD/YY format
    return formatInTimeZone(dateObj, timezone, 'MM/dd/yy');
  } catch (error) {
    console.error('Error formatting date', error);
    return '';
  }
}

/**
 * formatDate for list rows: parse + timezone-format per row per render adds up while
 * scrolling. Results only depend on the input and "now" (today / this month), so cache them
 * per minute, bounded.
 */
const listDateCache = new Map<string, string>();
let listDateCacheMinute = -1;
const LIST_DATE_CACHE_MAX = 2000;

export function formatListDate(dateInput: string): string {
  const minute = Math.floor(Date.now() / 60_000);
  if (minute !== listDateCacheMinute || listDateCache.size > LIST_DATE_CACHE_MAX) {
    listDateCache.clear();
    listDateCacheMinute = minute;
  }
  const key = getMailTimezone() + dateInput;
  let formatted = listDateCache.get(key);
  if (formatted === undefined) {
    formatted = formatDate(dateInput);
    listDateCache.set(key, formatted);
  }
  return formatted;
}

const mailDaysAgo = (date: Date) =>
  differenceInCalendarDays(
    toZonedTime(new Date(), getMailTimezone()),
    toZonedTime(date, getMailTimezone()),
  );

/** The heading a mail list row sits under: Today, Yesterday, Monday, December 9. */
export function dayLabel(dateInput: string, locale?: string): string {
  const date = parseAndValidateDate(dateInput);
  if (!date) return '';
  const days = mailDaysAgo(date);
  if (days === 0 || days === 1) {
    const word = new Intl.RelativeTimeFormat(locale, { numeric: 'auto' }).format(-days, 'day');
    return word.charAt(0).toLocaleUpperCase(locale) + word.slice(1);
  }
  const thisYear = date.getFullYear() === new Date().getFullYear();
  return new Intl.DateTimeFormat(locale, {
    timeZone: getMailTimezone(),
    ...(days > 1 && days < 7
      ? { weekday: 'long' }
      : { month: 'long', day: 'numeric', ...(thisYear ? {} : { year: 'numeric' }) }),
  }).format(date);
}

/** Beside a row: the clock today and yesterday, then the weekday, then the date. */
export function listTime(dateInput: string, locale?: string): string {
  const date = parseAndValidateDate(dateInput);
  if (!date) return '';
  const days = mailDaysAgo(date);
  const thisYear = date.getFullYear() === new Date().getFullYear();
  return new Intl.DateTimeFormat(locale, {
    timeZone: getMailTimezone(),
    ...(days <= 1
      ? { hour: 'numeric', minute: '2-digit' }
      : days < 7
        ? { weekday: 'short' }
        : thisYear
          ? { month: 'short', day: 'numeric' }
          : { year: '2-digit', month: 'numeric', day: 'numeric' }),
  }).format(date);
}

export const formatTime = (date: string) => {
  const dateObj = parseAndValidateDate(date);
  if (!dateObj) {
    return '';
  }

  try {
    const timezone = getMailTimezone();

    // Always return the time in h:mm a format
    return formatInTimeZone(dateObj, timezone, 'h:mm a');
  } catch (error) {
    console.error('Error formatting time', error);
    return '';
  }
};

export const cleanEmailAddress = (email: string = '') => {
  return email.replace(/[<>]/g, '').trim();
};

export const truncateFileName = (name: string, maxLength = 15) => {
  if (name.length <= maxLength) return name;
  const extIndex = name.lastIndexOf('.');
  if (extIndex !== -1 && name.length - extIndex <= 5) {
    return `${name.slice(0, maxLength - 5)}...${name.slice(extIndex)}`;
  }
  return `${name.slice(0, maxLength)}...`;
};

export const extractFilterValue = (filter: string): string => {
  if (!filter || !filter.includes(':')) return '';

  const colonIndex = filter.indexOf(':');
  const value = filter.substring(colonIndex + 1);

  return value || '';
};

export const defaultPageSize = 20;

export function createSectionId(title: string) {
  return title.toLowerCase().replace(/[^a-z0-9]+/g, '-');
}

export const formatFileSize = (bytes: number): string => {
  if (bytes === 0) return '0 Bytes';
  const k = 1024;
  const sizes = ['Bytes', 'KB', 'MB', 'GB'];
  const i = Math.floor(Math.log(bytes) / Math.log(k));
  return parseFloat((bytes / Math.pow(k, i)).toFixed(2)) + ' ' + sizes[i];
};

export const getFileIcon = (mimeType: string): string => {
  if (mimeType === 'application/pdf') return '📄';
  if (mimeType === 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet') return '📊';
  if (mimeType === 'application/vnd.openxmlformats-officedocument.wordprocessingml.document')
    return '📝';
  if (mimeType.includes('image')) return ''; // Empty for images as they're handled separately
  return '📎'; // Default icon
};

export const convertJSONToHTML = (json: unknown): string => {
  if (!json) return '';

  // Handle different types
  if (typeof json === 'string') return json;
  if (typeof json === 'number' || typeof json === 'boolean') return json.toString();
  if (json === null) return '';

  // Handle arrays
  if (Array.isArray(json)) {
    return json.map((item) => convertJSONToHTML(item)).join('');
  }

  // Handle objects (assuming they might have specific email content structure)
  if (typeof json === 'object') {
    const node = json as Record<string, unknown>;
    return convertContentNodeToHTML(node);
  }
  return '';
};

const convertContentNodeToHTML = (json: Record<string, unknown>): string => {
  // Check if it's a text node
  if (json.type === 'text') {
    let text = typeof json.text === 'string' ? json.text : '';

    // Apply formatting if present
    if (json.bold) text = `<strong>${text}</strong>`;
    if (json.italic) text = `<em>${text}</em>`;
    if (json.underline) text = `<u>${text}</u>`;
    if (json.code) text = `<code>${text}</code>`;

    return text;
  }

  // Handle paragraph
  if (json.type === 'paragraph') {
    return `<p>${convertJSONToHTML(json.children)}</p>`;
  }

  // Handle headings
  if (typeof json.type === 'string' && json.type.startsWith('heading-')) {
    const level = json.type.split('-')[1];
    return `<h${level}>${convertJSONToHTML(json.children)}</h${level}>`;
  }

  // Handle lists
  if (json.type === 'bulleted-list') {
    return `<ul>${convertJSONToHTML(json.children)}</ul>`;
  }

  if (json.type === 'numbered-list') {
    return `<ol>${convertJSONToHTML(json.children)}</ol>`;
  }

  if (json.type === 'list-item') {
    return `<li>${convertJSONToHTML(json.children)}</li>`;
  }

  // Handle links
  if (json.type === 'link') {
    return `<a href="${json.url}">${convertJSONToHTML(json.children)}</a>`;
  }

  // Handle images
  if (json.type === 'image') {
    return `<img src="${json.url}" alt="${json.alt || ''}" />`;
  }

  // Handle blockquote
  if (json.type === 'block-quote') {
    return `<blockquote>${convertJSONToHTML(json.children)}</blockquote>`;
  }

  // Handle code blocks
  if (json.type === 'code-block') {
    return `<pre><code>${convertJSONToHTML(json.children)}</code></pre>`;
  }

  // If it has children property, process it
  if (json.children) {
    return convertJSONToHTML(json.children);
  }

  // Process all other properties
  return Object.values(json)
    .map((value) => convertJSONToHTML(value))
    .join('');
};

export const getEmailLogo = (email: string) => {
  if (!import.meta.env.VITE_PUBLIC_IMAGE_API_URL) return '';
  return import.meta.env.VITE_PUBLIC_IMAGE_API_URL + email;
};

export const generateConversationId = (): string => {
  return `conv_${Date.now()}_${Math.random().toString(36).substring(2, 9)}`;
};

export const contentToHTML = (content: string) => `
<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Transitional//EN" "http://www.w3.org/TR/xhtml1/DTD/xhtml1-transitional.dtd">
<html xmlns="http://www.w3.org/1999/xhtml">
<head>
<meta http-equiv="Content-Type" content="text/html; charset=UTF-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0"/>
</head>
<body style="margin: 0; padding: 0;">
${content}
</body></html>`;

export const getMainSearchTerm = (searchQuery: string): string => {
  // Don't highlight terms if this is a date-based search
  const datePatterns = [
    /emails?\s+from\s+(\w+)\s+(\d{4})/i, // "emails from [month] [year]"
    /emails?\s+from\s+(\w+)/i, // "emails from [month]"
    /emails?\s+from\s+(\d{4})/i, // "emails from [year]"
    /emails?\s+from\s+last\s+(\w+)/i, // "emails from last [time period]"
    /emails?\s+from\s+(\d+)\s+(\w+)\s+ago/i, // "emails from [X] [time period] ago"
  ];

  // If it's a date-based search, don't highlight anything
  for (const pattern of datePatterns) {
    if (searchQuery.match(pattern)) {
      return '';
    }
  }

  // Handle other natural language queries
  const naturalLanguageMatches = {
    'emails from': /emails?\s+from\s+(\w+)/i,
    'mail from': /mail\s+from\s+(\w+)/i,
    from: /\bfrom\s+(\w+)/i,
    to: /\bto\s+(\w+)/i,
    about: /\babout\s+(\w+)/i,
    regarding: /\bregarding\s+(\w+)/i,
  };

  // Try to match natural language patterns
  for (const [, pattern] of Object.entries(naturalLanguageMatches)) {
    const match = searchQuery.match(pattern);
    if (match && match[1]) {
      return match[1];
    }
  }

  // If no natural language match, remove search operators and date-related terms
  const cleanedQuery = searchQuery
    .replace(/\b(from|to|subject|has|in|after|before):\s*/gi, '')
    .replace(/\b(is|has):\s*/gi, '')
    .replace(
      /\b(january|february|march|april|may|june|july|august|september|october|november|december)\b/gi,
      '',
    )
    .replace(/\b\d{4}\b/g, '') // Remove 4-digit years
    .replace(/["']/g, '')
    .trim();

  // Split by spaces and get the first meaningful term
  const terms = cleanedQuery.split(/\s+/);
  return terms[0] || '';
};

export function parseNaturalLanguageSearch(query: string): string {
  // Common search patterns
  const patterns = [
    // From pattern
    {
      regex: /^from\s+([^:\s]+)/i,
      transform: (match: string[]) => `from:${match[1]}`,
    },
    // To pattern
    {
      regex: /^to\s+([^:\s]+)/i,
      transform: (match: string[]) => `to:${match[1]}`,
    },
    // Subject pattern
    {
      regex: /^subject\s+([^:\s]+)/i,
      transform: (match: string[]) => `subject:${match[1]}`,
    },
    // Has attachment pattern
    {
      regex: /^has\s+(attachment|file)/i,
      transform: () => 'has:attachment',
    },
    // Is pattern (unread, read, starred)
    {
      regex: /^is\s+(unread|read|starred)/i,
      transform: (match: string[]) => `is:${match[1]}`,
    },
  ];

  // Check if query matches any pattern
  for (const pattern of patterns) {
    const match = query.match(pattern.regex);
    if (match) {
      return pattern.transform(match);
    }
  }

  return query;
}

export function parseNaturalLanguageDate(query: string): { from?: Date; to?: Date } | null {
  const now = new Date();
  const currentYear = now.getFullYear();

  // Common date patterns
  const patterns = [
    // "emails from [month] [year]"
    {
      regex: /(?:emails?|mail)\s+from\s+(\w+)\s+(\d{4})/i,
      transform: (match: string[]) => {
        const monthNames = [
          'january',
          'february',
          'march',
          'april',
          'may',
          'june',
          'july',
          'august',
          'september',
          'october',
          'november',
          'december',
        ];
        const monthIndex = monthNames.findIndex((m) =>
          m.toLowerCase().startsWith(match[1]?.toLowerCase() ?? ''),
        );
        if (monthIndex === -1) return null;

        const year = parseInt(match[2] ?? currentYear.toString());
        const from = new Date(year, monthIndex, 1);
        const to = new Date(year, monthIndex + 1, 0); // Last day of the month
        return { from, to };
      },
    },
    // "emails from [month]" (assumes current year)
    {
      regex: /(?:emails?|mail)\s+from\s+(\w+)/i,
      transform: (match: string[]) => {
        const monthNames = [
          'january',
          'february',
          'march',
          'april',
          'may',
          'june',
          'july',
          'august',
          'september',
          'october',
          'november',
          'december',
        ];
        const monthIndex = monthNames.findIndex((m) =>
          m.toLowerCase().startsWith(match[1]?.toLowerCase() ?? ''),
        );
        if (monthIndex === -1) return null;

        const from = new Date(currentYear, monthIndex, 1);
        const to = new Date(currentYear, monthIndex + 1, 0); // Last day of the month
        return { from, to };
      },
    },
  ];

  // Check if query matches any pattern
  for (const pattern of patterns) {
    const match = query.match(pattern.regex);
    if (match) {
      const result = pattern.transform(match);
      if (result) {
        return result;
      }
    }
  }

  return null;
}

export const categorySearchValues = [
  'is:important NOT is:sent NOT is:draft',
  'NOT is:draft (is:inbox OR (is:sent AND to:me))',
  'is:personal NOT is:sent NOT is:draft',
  'is:updates NOT is:sent NOT is:draft',
  'is:promotions NOT is:sent NOT is:draft',
  'is:unread NOT is:sent NOT is:draft',
];

export const cleanSearchValue = (q: string): string => {
  const escapedValues = categorySearchValues.map((value) =>
    value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'),
  );
  return q
    .replace(new RegExp(escapedValues.join('|'), 'g'), '')
    .replace(/\s+/g, ' ')
    .trim();
};

const delay = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

export const withExponentialBackoff = async <T>(
  operation: () => Promise<T>,
  maxRetries = 3,
  initialDelay = 1000,
  maxDelay = 10000,
): Promise<T> => {
  let retries = 0;
  let delayMs = initialDelay;

  while (true) {
    try {
      return await operation();
    } catch (error) {
      if (retries >= maxRetries) {
        throw error;
      }

      const details =
        typeof error === 'object' && error !== null ? (error as Record<string, unknown>) : {};
      const firstError: unknown = Array.isArray(details.errors) ? details.errors[0] : undefined;
      const reason =
        typeof firstError === 'object' && firstError !== null && 'reason' in firstError
          ? firstError.reason
          : undefined;
      const isRateLimit =
        details.code === 429 ||
        reason === 'rateLimitExceeded' ||
        reason === 'userRateLimitExceeded';

      if (!isRateLimit) {
        throw error;
      }

      await delay(delayMs);

      delayMs = Math.min(delayMs * 2 + Math.random() * 1000, maxDelay);
      retries++;
    }
  }
};
