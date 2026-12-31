x=b
trap 'echo "EXIT:$?:$x" >&2' EXIT
i=0
until (( i >= 3 )); do
  (( ++i ))
  x+=a
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      x+=z
      printf '%s\0' "98:$x:$i:$j" >&2
      [[ $x = a* ]]
      return 0
    }
    inner b && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer "$x" b
  if [[ $x = b* ]]; then continue; fi
done
exit "$?"
