x=ab
{
  read -r v
  i=0
  until (( i >= 3 )); do
    (( ++i ))
    outer() {
      local x=$1
      inner() {
        local v=$x
        set -E
        trap 'echo "ERR:$?:$x" >&2' ERR
        (
          (
            (( n+=1 ))
            printf '<%s>\n' "60:$x:$1:$#"
            false
            exit 0
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
        trap - ERR
        return "$?"
      }
      inner b && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
    if [[ $x = b* ]]; then break; fi
    :
  done
} >out 2>&1 <<<"in-$x"
echo "fd:$?"
cat out
echo "end:$?:$x"
