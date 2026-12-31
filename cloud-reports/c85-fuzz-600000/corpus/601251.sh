x=ab
outer() {
  local x=$1
  inner() {
    local x=$1
    (
      (
        case "$x" in
          a*)
            for i in 1 2 3; do
              for j in a b; do
                if (( i == 2 )); then break 2; fi
                [[ -n $x ]] && {
                  set -T
                  trap 'echo "RETURN:$?:$x" >&2' RETURN
                  x+=z
                  printf '<%s>\n' "81:$x:$i:$j"
                  :
                  trap - RETURN
                } || echo "fallback:$?"
                :
              done
            done
          ;;
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        exit 3
      ) &
      wait "$!"
      echo "wait:$?"
    )
    return 0
  }
  inner "$@" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
exit "$?"
