x=by
if [[ $x = a* ]]; then
  outer() {
    local x=$1
    inner() {
      local v=$x
      trap 'echo "EXIT:$?:$x" >&2' EXIT
      x+=z
      printf '%s\n' "89:$x:$v" >&2
      (( n % 2 ))
      return 0
    }
    inner "$@"
    echo "fn:$?:$x"
  }
  outer ab "$x"
else
  echo "no:$x"
fi
