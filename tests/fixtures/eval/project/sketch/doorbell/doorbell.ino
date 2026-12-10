#include "config.h"

// Read a pin five times, 10 ms apart, and return the value seen most often.
// This ignores contact bounce on the push button.
int debounceRead(int pin) {
  int highs = 0;
  for (int i = 0; i < 5; i++) {
    if (digitalRead(pin) == HIGH) {
      highs++;
    }
    delay(10);
  }
  return highs >= 3 ? HIGH : LOW;
}

void ring() {
  digitalWrite(LED_PIN, HIGH);
  tone(BUZZER_PIN, 880, 300);
  delay(400);
  digitalWrite(LED_PIN, LOW);
}

void setup() {
  Serial.begin(SERIAL_BAUD);
  pinMode(LED_PIN, OUTPUT);
  pinMode(BUTTON_PIN, INPUT_PULLUP);
  pinMode(BUZZER_PIN, OUTPUT);
  Serial.println("doorbell ready");
}

void loop() {
  if (debounceRead(BUTTON_PIN) == LOW) {
    Serial.println("ring");
    ring();
  }
}
