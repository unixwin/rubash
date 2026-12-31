send() { local n=${1##*/}; printf barley >&"$n"; }
send >(tr a-z A-Z)
