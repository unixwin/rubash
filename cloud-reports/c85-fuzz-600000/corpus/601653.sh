x=a
trap 'echo "EXIT:$?:$x" >&2' EXIT
{
  read -r v
  i=0
  until (( i >= 3 )); do
    (( ++i ))
    if [[ $x = b* ]]; then break; fi
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        v=$(
          (( n+=1 ))
          printf '<%s>\n' "53:$?:$x"
          false
        )
        echo "sub:$?:$v"
        return 0
      }
      inner "$x" next && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer bx
    echo "iter:$?:$i"
  done
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
cat out
