import { describe, expect, it } from "vitest";
import { toneText, setToneText, TONE_CHOICES, type ToneFields } from "./radioTones";

const blank = (): ToneFields => ({ tx_tone: null, rx_tone: null, tx_dcs: null, rx_dcs: null, tx_dcs_inverted: false, rx_dcs_inverted: false });

describe("radio tones", () => {
  it("keeps transmit and receive separate, with DCS polarity", () => {
    const c = blank();
    expect(setToneText(c, "tx", "d23i")).toBe(true);
    expect(setToneText(c, "rx", "100")).toBe(true);
    expect(c).toMatchObject({ tx_dcs: 23, tx_dcs_inverted: true, rx_tone: 100, tx_tone: null, rx_dcs: null });
    expect(toneText(c, "tx")).toBe("D023I");
    expect(toneText(c, "rx")).toBe("100.0");
    expect(setToneText(c, "tx", " ")).toBe(true);
    expect(c).toMatchObject({ tx_dcs: null, tx_dcs_inverted: false, tx_tone: null, rx_tone: 100 });
  });

  it("rejects what a radio can't do and leaves the channel alone", () => {
    const c = blank();
    setToneText(c, "rx", "D754N");
    for (const bad of ["D089N", "100.1", "D023", "hello"]) expect(setToneText(c, "rx", bad)).toBe(false);
    expect(toneText(c, "rx")).toBe("D754N");
  });

  it("offers every standard choice once", () => {
    expect(TONE_CHOICES).toContain("88.5");
    expect(TONE_CHOICES).toContain("D023I");
    expect(new Set(TONE_CHOICES).size).toBe(TONE_CHOICES.length);
  });
});
