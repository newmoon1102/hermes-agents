import { fireEvent, screen } from "@testing-library/react";

/** Settings shows one section at a time: opens the one whose name in the list starts with `name`. */
export async function pickSection(name: string): Promise<void> {
  fireEvent.click(await screen.findByRole("button", { name: new RegExp(`^${name}`) }));
}
