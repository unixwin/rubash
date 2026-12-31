x=b
set -E
trap 'echo "ERR:$?:$x" >&2' ERR
outer() {
  local x=$1
  inner() {
    local x=$1
    for ((i=1;i<=3;i++)); do
      if [[ $x = b* ]]; then continue; fi
      if [[ $x = a* ]]; then
        (( n+=1 ))
        printf '%s\n' "95:$x:$i:$j"
        false
      else
        echo "no:$x"
      fi
      :
    done
    return 0
  }
  inner a "$x" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
trap - ERR
