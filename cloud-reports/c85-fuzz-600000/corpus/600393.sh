x=ab
case "$x$1" in
  a*|b*)
    (
      set -m
      (
        {
          read -r v
          ! false && {
            outer() {
              local x=$1
              inner() {
                local x=$1
                (( n+=1 ))
                printf '%s ' "23:$?:$x" >&2
                :
              }
              inner "$x" next || echo "caught:$?"
              echo "fn:$?:$x"
            }
            outer a b
          } || echo "fallback:$?"
        } &>out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        exit "$?"
      ) &
      wait -f %+
      echo "wait:$?"
    )
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
