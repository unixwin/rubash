# Process a later operand after a failed declaration
typeset -r first=bound
declare first=blocked second=ok
echo "$?:$first:$second"
