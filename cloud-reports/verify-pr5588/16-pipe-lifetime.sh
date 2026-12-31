printf 'first=[%s]\n' "${!PIPESTATUS*}"
printf 'next=[%s]\n' "${!PIPESTATUS*}"
unset PIPESTATUS
printf 'again=[%s]\n' "${!PIPESTATUS*}"
