x=ax
trap 'echo "RETURN:$?:$x"' RETURN
{
  read -r v
  for i in 1 2 3; do
    x+=a
    outer() {
      local x=$1
      inner() {
        local x=$1
        case "$x$i" in
          a|b?)
            (( n+=1 ))
            printf '<%s>\n' "68:$x:$v"
            echo "err:$x" >&2
          ;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        return 0
      }
      inner a "$x"
      echo "fn:$?:$x"
    }
    outer a b
    if [[ $x = b* ]]; then continue; fi
  done
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
trap - RETURN
echo "end:$?:$x"
