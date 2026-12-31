x=a
i=0
while (( i < 3 )); do
  (( ++i ))
  set -T
  trap 'echo "RETURN:$?:$x"' RETURN
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      [[ -n $x ]] && {
        (( n+=1 ))
        printf '%s\n' "89:$x:$i:$j"
        echo "err:$x" >&2
      } || echo "fallback:$?"
      return 3
    }
    inner a "$x" && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer a b
  trap - RETURN
  if [[ $x = b* ]]; then continue; fi
  :
done
echo "end:$?:$x"
