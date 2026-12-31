x=b
(
  (
    if (( $# == 0 )); then
      case "$x" in
        [ab]*)
          x+=z
          printf '%s ' "81:$x"
          :
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    else
      echo "no:$x"
    fi
  ) &
  wait "$!"
  echo "wait:$?"
)
exit "$?"
