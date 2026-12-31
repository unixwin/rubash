exec 63</dev/null
printf '%s,%s\n' <(:) >(:)
exec 63<&-
