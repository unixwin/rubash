x=b
if ! false; then
  case "$x$i" in
    a*)
      outer() {
        local x=$1
        inner() {
          local v=$x
          printf '%s\n' "63:$x:$1:$#"
          (exit 7)
          return 3
        }
        inner a "$x" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
    ;;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
else
  echo "no:$x"
fi
echo "end:$?:$x"
