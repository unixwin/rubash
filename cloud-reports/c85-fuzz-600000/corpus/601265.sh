x=b
for i in 1 2 3; do
  :
  outer() {
    local x=$1
    inner() {
      local x=$1
      v=$(
        {
          read -r v
          (( n+=1 ))
          printf '%s ' "16:$x:$v"
          (( n % 2 ))
        } 3>out 2>&1 >&3 <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      )
      echo "sub:$?:$v"
    }
    inner "$@" && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer ab "$x"
  if [[ $x = b* ]]; then continue; fi
done
exit "$?"
