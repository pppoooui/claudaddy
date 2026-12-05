import Cocoa
import ApplicationServices

func value(_ el: AXUIElement, _ name: String) -> CFTypeRef? {
    var out: CFTypeRef?
    AXUIElementCopyAttributeValue(el,name as CFString,&out)
    return out
}
func element(_ el: AXUIElement,_ name:String)->AXUIElement? {
    guard let x=value(el,name),CFGetTypeID(x)==AXUIElementGetTypeID() else{return nil}
    return (x as! AXUIElement)
}
func str(_ e:AXUIElement,_ k:String)->String { value(e,k) as? String ?? "" }
func fail(_ msg:String)->Never { fputs(msg,stderr);exit(1) }
guard AXIsProcessTrustedWithOptions(["AXTrustedCheckOptionPrompt":true] as CFDictionary) else {
    fail("请在系统设置中允许辅助功能后重试")
}
sleep(5)
guard let app=NSWorkspace.shared.frontmostApplication,
      app.bundleIdentifier=="com.anthropic.claudefordesktop" else {fail("请切换到官方 Code 窗口")}
let ax=AXUIElementCreateApplication(app.processIdentifier)
AXUIElementSetAttributeValue(ax,"AXManualAccessibility" as CFString,kCFBooleanTrue)
usleep(300000)
guard let win=element(ax,"AXFocusedWindow") else {fail("无法识别窗口")}
let lock=open(NSTemporaryDirectory()+"cd-\(app.processIdentifier)-\(CFHash(win))",O_CREAT|O_RDWR,0o600)
guard lock >= 0, flock(lock,LOCK_EX|LOCK_NB)==0 else {fail("窗口已绑定")}
func focused()->Bool {
    NSWorkspace.shared.frontmostApplication?.processIdentifier==app.processIdentifier &&
    element(ax,"AXFocusedWindow")==win
}
func sendButton(_ point:CGPoint)->AXUIElement? {
    var hit:AXUIElement?
    AXUIElementCopyElementAtPosition(ax,Float(point.x),Float(point.y),&hit)
    for _ in 0..<5 {
        guard let e=hit else {break}
        if str(e,"AXRole")=="AXButton" && element(e,"AXWindow")==win {
            let labels=["AXTitle","AXDescription","AXHelp"].map{str(e,$0).lowercased()}
            if labels.contains(where:{["send","send message","send prompt","发送","发送消息","傳送","傳送訊息","發送","送出"].contains($0)}) {return e}
        }
        hit=element(e,"AXParent")
    }
    return nil
}
func page(_ input:AXUIElement)->String {
    var current:AXUIElement?=input
    for _ in 0..<60 {
        guard let e=current else{break}
        if str(e,"AXRole")=="AXWebArea",let url=value(e,"AXURL"){return String(describing:url)}
        current=element(e,"AXParent")
    }
    return ""
}
// Once Desktop assigns a session URL, refuse other sessions in this window.
var boundPage:String?
var busy=false
var swallow=false
var tap:CFMachPort?
func handle(_ type:CGEventType,_ ev:CGEvent)->Bool {
    if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
        if let tap=tap {CGEvent.tapEnable(tap:tap,enable:true)}
        return false
    }
    if type == .leftMouseUp && swallow {swallow=false;return true}
    let hot=type == .keyDown && ev.flags.contains([.maskCommand,.maskAlternate]) &&
        ev.getIntegerValueField(.keyboardEventKeycode)==17
    guard hot || type == .leftMouseDown, focused() else{return false}
    let button=hot ? nil : sendButton(ev.location)
    guard hot || button != nil else{return false}
    swallow = !hot
    guard !busy,let input=element(ax,"AXFocusedUIElement"),
          str(input,"AXRole")=="AXTextArea",element(input,"AXWindow")==win,
          let draft=value(input,"AXValue") as? String,!draft.isEmpty else {NSSound.beep();return true}
    let title=str(win,"AXTitle")
    let session=page(input)
    guard session.contains("/code") else {NSSound.beep();return true}
    if let bound=boundPage, bound != session {NSSound.beep();return true}
    if let url=URL(string:session), !["new","code"].contains(url.lastPathComponent) {
        boundPage=session
    }
    let point=ev.location
    busy=true
    DispatchQueue.global().async {
        print(Data(draft.utf8).base64EncodedString());fflush(stdout)
        guard let line=readLine() else{exit(0)}
        DispatchQueue.main.async {
            func matches(_ text:String)->Bool {
                focused() && str(win,"AXTitle")==title && page(input)==session &&
                element(ax,"AXFocusedUIElement")==input && str(input,"AXValue")==text
            }
            guard let data=Data(base64Encoded:line),let translated=String(data:data,encoding:.utf8),
                  !translated.isEmpty,matches(draft) else {busy=false;NSSound.beep();return}
            if translated != draft {
                let result=AXUIElementSetAttributeValue(input,"AXValue" as CFString,translated as CFString)
                if result != .success {
                    var range=CFRange(location:0,length:draft.utf16.count)
                    guard matches(draft),let selection=AXValueCreate(.cfRange,&range),
                          AXUIElementSetAttributeValue(input,"AXSelectedTextRange" as CFString,selection) == .success,
                          str(input,"AXSelectedText")==draft,matches(draft),
                          AXUIElementSetAttributeValue(input,"AXSelectedText" as CFString,translated as CFString) == .success
                    else {busy=false;NSSound.beep();return}
                }
            }
            // Electron updates its accessibility tree asynchronously.
            DispatchQueue.main.asyncAfter(deadline:.now()+0.25) {
                defer {busy=false}
                guard matches(translated) else {NSSound.beep();return}
                if let b=button {
                    guard sendButton(point)==b, matches(translated),
                          AXUIElementPerformAction(b,"AXPress" as CFString) == .success
                    else {NSSound.beep();return}
                }
            }
        }
    }
    return true
}
tap=CGEvent.tapCreate(tap:.cgSessionEventTap,place:.headInsertEventTap,options:.defaultTap,
 eventsOfInterest:1030,callback:{_,type,event,_ in handle(type,event) ? nil : Unmanaged.passUnretained(event)},userInfo:nil)
guard let port=tap else {fail("无法监听快捷操作")}
CFRunLoopAddSource(CFRunLoopGetMain(),CFMachPortCreateRunLoopSource(nil,port,0),.commonModes)
_ = Timer.scheduledTimer(withTimeInterval:2,repeats:true){_ in
    if getppid()==1 || app.isTerminated || value(win,"AXRole")==nil {exit(0)}
}
print("ready");fflush(stdout)
CFRunLoopRun()
