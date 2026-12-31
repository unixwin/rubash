x=by
[[ $x = a* ]] && {
  (
    set -m
    (
      case "$x" in
        [ab]*)
          trap 'echo "EXIT:$?:$x" >&2' EXIT
          (( n+=1 ))
          printf '%s\n' "17:$?:$x"
          (exit 1)
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      exit 3
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
} || echo "fallback:$?"
