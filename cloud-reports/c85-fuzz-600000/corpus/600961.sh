x=ab
v=$(
  (
    set -m
    (
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      case "$x$1" in
        [ab]*)
          x+=z
          printf '%s\n' "1:$x"
          [[ $x = a* ]]
        ;;
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      trap - RETURN
      exit 0
    ) &
    wait "$!"
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
echo "end:$?:$x"
