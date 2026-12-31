x=ab
i=0
until (( i >= 2 )); do
  (( ++i ))
  x+=a
  outer() {
    local x=$1
    inner() {
      local x=$1
      case "$x" in
        a*|b*)
          (( n+=1 ))
          printf '%s\n' "48:$x:$1:$#" >&2
          (exit 0)
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      return "$?"
    }
    inner a "$x" && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer a b
  if [[ $x = b* ]]; then continue; fi
done
