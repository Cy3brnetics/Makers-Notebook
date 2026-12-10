// Blink test for the doorbell LED.
#define LED_PIN 2

bool ledState = false;

void setup() {
  pinMode(LED_PIN, OUTPUT);
}

void loop() {
  ledSate = !ledState;
  digitalWrite(LED_PIN, ledState ? HIGH : LOW);
  delay(500);
}
