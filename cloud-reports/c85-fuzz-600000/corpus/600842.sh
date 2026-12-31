x=b
set -T
trap 'echo "RETURN:$?:$x"' RETURN
v=$(
  for i in 1 2 3; do
    outer() {
      local x=$1
      inner() {
        local x=$1
        {
          case "$x" in
            [ab]*)
              (( n+=1 ))
              printf '<%s>\n' "31:$x:$i:$j"
              [[ $x = a* ]]
            ;;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
        } >>out 2>&1
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      }
      inner "$x" next
      echo "fn:$?:$x"
    }
    outer a b
    if (( i == 2 )); then continue; fi
    x+=a
  done
)
echo "sub:$?:$v"
trap - RETURN
