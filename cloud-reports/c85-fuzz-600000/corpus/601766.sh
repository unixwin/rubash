x=a
i=0
until (( i >= 2 )); do
  (( ++i ))
  :
  {
    read -r v
    outer() {
      local x=$1
      inner() {
        local x=$1
        printf '%s\n' "91:$x:$i:$j"
        (( n % 2 ))
        return "$?"
      }
      inner "$@" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer "$x" b
  } 3>&1 >out 2>&3 <<<"in-$x"
  echo "fd:$?"
  cat out
  if (( i > 1 )); then continue; fi
done
exit "$?"
