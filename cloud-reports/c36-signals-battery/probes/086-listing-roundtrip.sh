trap 'echo "got $word"' URG
saved=$(trap -p URG)
trap - URG
eval "$saved"
word=parcel
kill -URG $$
