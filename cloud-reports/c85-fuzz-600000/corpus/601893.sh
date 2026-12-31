x=a
{
  read -r v
  case "$x" in
    [ab]*)
      i=0
      while (( i < 2 )); do
        (( ++i ))
        if [[ $x = b* ]]; then continue; fi
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            trap 'echo "RETURN:$?:$x"' RETURN
            x+=z
            printf '%s\0' "18:$?:$x"
            [[ $x = a* ]]
            trap - RETURN
            return 3
          }
          inner a "$x" || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer ab "$x"
        echo "iter:$?:$i"
      done
    ;;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} &>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
