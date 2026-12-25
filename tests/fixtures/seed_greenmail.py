#!/usr/bin/env python3
"""Seed the local GreenMail test server with a synthetic mailbox.

Usage: python3 seed_greenmail.py [--host 127.0.0.1] [--smtp 3025] [--imap 3143]
Users: alice@test.emayl / password123  and  bob@test.emayl / password123 (must match launch script)

Fixtures cover: plain text, HTML, multipart/alternative, attachments (fake pdf), unicode,
a 5-message reply thread, sanitization traps (script tag, javascript: link, tracking pixel,
hidden preheader), and bulk newsletters (for category tests).
"""
import argparse, sys
from email.message import EmailMessage
from email.utils import formatdate, make_msgid
import imaplib, smtplib

A = ("alice@test.emayl", "password123")
B = ("bob@test.emayl", "password123")
NL = chr(10)

def send(smtp_host, smtp_port, msg, frm, to):
    import base64
    with smtplib.SMTP(smtp_host, smtp_port, timeout=10) as s:
        s.ehlo()
        try:
            s.login(frm, "password123", initial_response_ok=True)
        except smtplib.SMTPException:
            pass  # fall back to unauthenticated send (test server)
        s.send_message(msg, from_addr=frm, to_addrs=to)

def plain(frm, to, subject, body):
    m = EmailMessage()
    m["From"], m["To"], m["Subject"] = frm, to, subject
    m["Date"] = formatdate()
    m["Message-ID"] = make_msgid(domain="test.emayl")
    m.set_content(body)
    return m

def html(frm, to, subject, html_body):
    m = EmailMessage()
    m["From"], m["To"], m["Subject"] = frm, to, subject
    m["Date"] = formatdate()
    m["Message-ID"] = make_msgid(domain="test.emayl")
    m.set_content("This email is HTML only. View in a modern client.")
    m.add_alternative(html_body, subtype="html")
    return m

def with_attachment(frm, to, subject, body):
    m = EmailMessage()
    m["From"], m["To"], m["Subject"] = frm, to, subject
    m["Date"] = formatdate()
    m["Message-ID"] = make_msgid(domain="test.emayl")
    m.set_content(body)
    fake_pdf = b"%PDF-1.4 fake-pdf-for-tests" + NL.encode() + b"%%EOF"
    m.add_attachment(fake_pdf, maintype="application", subtype="pdf", filename="report.pdf")
    return m

def newsletter(frm, to, subject):
    return html(frm, to, subject, "<html><body>" + NL +
      '  <div style="display:none">hidden preheader should be removed by sanitizer</div>' + NL +
      "<h1>" + subject + "</h1><p>Seasonal deals await! " + NL +
      '  <a href="https://example.com/deal">Shop now</a></p>' + NL +
      '  <img src="https://tracker.example.com/pixel.gif" width="1" height="1">' + NL +
      '  <p><a href="javascript:alert(1)">bad link must be stripped</a></p>' + NL +
      "<script>alert('must never run')</script>" + NL +
      "  </body></html>")

def reply_chain(smtp_host, smtp_port):
    """5-message thread via In-Reply-To/References."""
    ids = []
    subj = "Quarterly planning"
    m1 = plain(B[0], A[0], subj, "Proposing we move the review to Thursday. Thoughts?")
    send(smtp_host, smtp_port, m1, B[0], [A[0]])
    ids.append(m1["Message-ID"])
    bodies = [
        (A[0], B[0], "Thursday works for me. 10:30?"),
        (B[0], A[0], "10:30 confirmed. I'll bring the roadmap."),
        (A[0], B[0], "Perfect. Adding OpenMayl team as optional attendees."),
        (B[0], A[0], "Done. Calendar invite sent."),
    ]
    for i, (frm, to, body) in enumerate(bodies, start=2):
        m = plain(frm, to, "Re: " + subj, body)
        m["In-Reply-To"] = ids[-1]
        m["References"] = " ".join(ids)
        send(smtp_host, smtp_port, m, frm, [to])
        ids.append(m["Message-ID"])

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--host", default="127.0.0.1")
    ap.add_argument("--smtp", type=int, default=3025)
    ap.add_argument("--imap", type=int, default=3143)
    args = ap.parse_args()

    welcome = "Hello Alice," + NL + NL + "This is the first message in your OpenMayl test mailbox." + NL + NL + "- Bob"
    send(args.host, args.smtp, plain(B[0], A[0], "Welcome to your new inbox", welcome), B[0], [A[0]])

    mockups = ("<html><body>" + NL +
      '<h2 style="color:#1a1a1a">v2 mockups attached inline</h2>' + NL +
      "<p>Check the <b>hero section</b> and the pricing grid.</p>" + NL +
      '<table cellpadding="8" border="1"><tr><td>Hero</td><td>Dark, bold</td></tr><tr><td>Pricing</td><td>3 tiers</td></tr></table>' + NL +
      "</body></html>")
    send(args.host, args.smtp, html("design@studio.example", A[0], "Mockups for the new site", mockups), "design@studio.example", [A[0]])

    invoice = "Invoice attached. Amount due: $12.00"
    send(args.host, args.smtp, with_attachment("billing@saas.example", A[0], "Your November invoice", invoice), "billing@saas.example", [A[0]])

    uni = ("Yuki desu." + NL + NL + "UTF-8 nihongo test desu. Emoji: mail + party" + NL + NL + "- Yuki")
    send(args.host, args.smtp, plain("yuki@tokyo.example", A[0], "Multilingual test (nihongo)", uni), "yuki@tokyo.example", [A[0]])

    reply_chain(args.host, args.smtp)
    for i in range(1, 9):
        send(args.host, args.smtp, newsletter("deals@shop" + str(i) + ".example", A[0], "Weekly deals #" + str(i)), "deals@shop" + str(i) + ".example", [A[0]])
    send(args.host, args.smtp, newsletter("alerts@bank.example", A[0], "Your statement is ready"), "alerts@bank.example", [A[0]])

    sent_seed = "Alice to Bob, to populate Sent."
    send(args.host, args.smtp, plain(A[0], B[0], "Sent-folder seed", sent_seed), A[0], [B[0]])

    with imaplib.IMAP4(args.host, args.imap) as im:
        im.login(*A)
        typ, data = im.select("INBOX")
        typ, data = im.search(None, "ALL")
        n_inbox = len(data[0].split())
    print("OK: seeded; INBOX for " + A[0] + " now has " + str(n_inbox) + " messages")

if __name__ == "__main__":
    sys.exit(main() or 0)
