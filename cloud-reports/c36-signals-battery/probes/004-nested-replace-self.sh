second() { echo replacement; }
trap 'echo initial; trap second USR1; kill -USR1 $$; echo tail' USR1
kill -USR1 $$
kill -USR1 $$
