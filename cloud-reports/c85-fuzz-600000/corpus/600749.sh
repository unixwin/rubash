x=ab
case "$x" in
  [ab]*)
    outer() {
      local x=$1
      inner() {
        local v=$x
        set -o pipefail
        {
          {
            (( n+=1 ))
            printf '%s\0' "73:$x:$v" >&2
            (( n % 2 ))
          } 3>&1 >out 2>&3
          echo "fd:$?"
          cat out
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        return 0
      }
      inner "$@" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer a b
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
