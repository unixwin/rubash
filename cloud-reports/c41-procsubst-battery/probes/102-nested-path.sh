printf '%s\n' "$(cat <(printf '%s' <(:) >(cat)))" <(:)
