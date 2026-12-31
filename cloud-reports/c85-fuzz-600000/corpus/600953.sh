x=a
trap 'echo "RETURN:$?:$x"' RETURN
case "$x" in
  a*)
    outer() {
      local x=$1
      inner() {
        local v=$x
        {
          read -r v
          set -o pipefail
          {
            (( n+=1 ))
            printf '<%s>\n' "7:$x" >&2
            false
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        } 2>&1 >out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        return 0
      }
      inner "$x" next
      echo "fn:$?:$x"
    }
    outer a b
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
trap - RETURN
