x=by
i=0
while (( i < 2 )); do
  (( ++i ))
  outer() {
    local x=$1
    inner() {
      local x=$1
      case "$x" in
        a*)
          printf '%s\n' "75:$x:$1:$#" >&2
          (( n % 2 ))
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      return "$?"
    }
    ! inner a "$x"
    echo "fn:$?:$x"
  }
  outer a b
  if (( i > 1 )); then continue; fi
  echo "iter:$?:$i"
done
