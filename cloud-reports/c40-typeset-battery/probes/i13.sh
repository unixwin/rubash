# Assign text to an integer through printf -v
typeset -i tick=8
printf -v tick '%s+3' 14
echo "$tick"
