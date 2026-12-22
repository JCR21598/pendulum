import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Modal } from "./dialogs";
import { Select } from "./Select";

afterEach(cleanup);

const OPTIONS = ["Apple", "Avocado", "Banana", "Cherry"].map((label) => ({ value: label.toLowerCase(), label }));

function setup(start = "apple") {
  const onChange = vi.fn();
  const onCancel = vi.fn();
  function Example() {
    const [value, setValue] = useState(start);
    return (
      <Modal title="Example" onCancel={onCancel}>
        <span id="fruit">Fruit</span>
        <Select
          labelledBy="fruit"
          autoFocus
          value={value}
          options={OPTIONS}
          placeholder="Choose…"
          onChange={(next) => {
            onChange(next);
            setValue(next);
          }}
        />
        <button type="button">Next</button>
      </Modal>
    );
  }
  render(<Example />);
  return { onChange, onCancel, field: screen.getByRole("combobox", { name: "Fruit" }) };
}

/** The option the keyboard is on. */
const active = (field: HTMLElement) => document.getElementById(field.getAttribute("aria-activedescendant")!)?.textContent;

describe("Select", () => {
  it("opens on the chosen option, moves with the keyboard and picks with Enter", async () => {
    const { field, onChange } = setup("banana");
    await userEvent.keyboard("{ArrowDown}");
    expect(active(field)).toBe("Banana");
    await userEvent.keyboard("{ArrowDown}{ArrowDown}");
    expect(active(field)).toBe("Cherry");
    await userEvent.keyboard("{Home}{ArrowDown}");
    expect(onChange).not.toHaveBeenCalled();
    await userEvent.keyboard("{Enter}");
    expect(onChange).toHaveBeenCalledExactlyOnceWith("avocado");
    expect(field.textContent).toBe("Avocado");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(document.activeElement).toBe(field);
  });

  it("finds options by typing", async () => {
    const { field } = setup("");
    expect(field.textContent).toBe("Choose…");
    await userEvent.keyboard("a");
    expect(active(field)).toBe("Apple");
    await userEvent.keyboard("v");
    expect(active(field)).toBe("Avocado");
  });

  it("goes through options with the same first letter", async () => {
    const { field } = setup("cherry");
    await userEvent.keyboard("a");
    expect(active(field)).toBe("Apple");
    await userEvent.keyboard("a");
    expect(active(field)).toBe("Avocado");
  });

  it("closes the list, not the dialog, on Escape", async () => {
    const { field, onChange, onCancel } = setup();
    await userEvent.click(field);
    await userEvent.keyboard("{ArrowDown}{Escape}");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(onCancel).not.toHaveBeenCalled();
    expect(onChange).not.toHaveBeenCalled();
    await userEvent.keyboard("{Escape}");
    expect(onCancel).toHaveBeenCalledOnce();
  });

  it("closes without choosing when focus leaves or the field is clicked again", async () => {
    const { field, onChange } = setup();
    await userEvent.click(field);
    await userEvent.click(field);
    expect(screen.queryByRole("listbox")).toBeNull();
    await userEvent.click(field);
    await userEvent.keyboard("{ArrowDown}{Tab}");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Next" }));
    expect(onChange).not.toHaveBeenCalled();
  });

  it("closes on a click beside the dialog, which keeps the focus", async () => {
    const { field } = setup();
    await userEvent.click(field);
    expect(screen.getByRole("listbox")).toBeTruthy();
    const box = screen.getByRole("dialog");
    await userEvent.click(box.parentElement!);
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(box.contains(document.activeElement)).toBe(true);
  });
});
