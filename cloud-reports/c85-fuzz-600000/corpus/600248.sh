x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    [[ -n $x ]] && {
      for i in 1 2 3; do
        x+=a
        case "$x" in
          [ab]*)
            (
              (
                x+=z
                printf '<%s>\n' "16:$x:$i:$j" >&2
                false
                exit 0
              ) &
              wait "$!"
              echo "wait:$?"
            )
          ;;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        if (( i > 1 )); then break; fi
      done
    } || echo "fallback:$?"
    return 0
  }
  ! inner "$@"
  echo "fn:$?:$x"
}
outer a b
exit "$?"
