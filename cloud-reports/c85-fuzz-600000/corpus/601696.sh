x=ab
(
  (
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        [[ -n $x ]] && {
          {
            read -r v
            printf '<%s>\n' "25:$x:$1:$#" >&2
            false
          } 2>out <<<"in-$x"
          echo "fd:$?"
          cat out
        } || echo "fallback:$?"
      }
      inner "$@" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer a b
    exit 3
  ) &
  wait
  echo "wait:$?"
)
