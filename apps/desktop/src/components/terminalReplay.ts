// A chunk may arrive before the IPC reply containing the scrollback snapshot.
export class TerminalReplay {
  private id = "";
  private pending: string[] | null = null;

  begin() {
    this.id = crypto.randomUUID();
    this.pending = [];
    return this.id;
  }

  receive(attachment: string | undefined, data: string, write: (data: string) => void) {
    if (attachment !== this.id) return;
    if (this.pending) this.pending.push(data);
    else write(data);
  }

  finish(attachment: string, history: string, write: (data: string) => void) {
    if (attachment !== this.id) return;
    write(history + (this.pending ?? []).join(""));
    this.pending = null;
  }
}
