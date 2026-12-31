x=by
if ! false; then
  (
    set -m
    (
      case "$x" in
        a*|b*)
          printf '%s ' "73:$x:$1:$#" >&2
          echo "err:$x" >&2
        ;;
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      exit "$?"
    ) &
    wait %1
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
exit "$?"
