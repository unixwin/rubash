x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    [[ -n $x ]] && {
      (
        (
          case "$x$i" in
            a|b?)
              i=0
              while (( i < 2 )); do
                (( ++i ))
                :
                x+=z
                printf '<%s>\n' "62:$x:$1:$#" >&2
                [[ $x = a* ]]
                if (( i == 2 )); then break; fi
              done
            ;;
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
          exit 0
        ) &
        wait
        echo "wait:$?"
      )
    } || echo "fallback:$?"
    return "$?"
  }
  inner "$@" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer bx
