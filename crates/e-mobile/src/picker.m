#import <UIKit/UIKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

// GPUI's iOS path prompt is unavailable. Import a copy, never a security-scoped bookmark.
typedef void (*ImportResult)(void *, const void *, size_t, int);
@interface EImport : NSObject <UIDocumentPickerDelegate, UIAdaptivePresentationControllerDelegate>
@property(nonatomic) void *context;
@property(nonatomic) ImportResult result;
@property(nonatomic) size_t limit;
@end

static EImport *active;
@implementation EImport
- (void)finish:(NSData *)data kind:(int)kind {
    if (active != self) return;
    active = nil;
    self.result(self.context, data.bytes, data.length, kind);
}
- (void)documentPickerWasCancelled:(UIDocumentPickerViewController *)picker {
    [self finish:nil kind:0];
}
- (void)presentationControllerDidDismiss:(UIPresentationController *)controller {
    [self finish:nil kind:0];
}
- (void)documentPicker:(UIDocumentPickerViewController *)picker didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls {
    NSURL *url = urls.firstObject;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        NSData *data = nil;
        if (url.isFileURL) {
            NSFileHandle *file = [NSFileHandle fileHandleForReadingFromURL:url error:nil];
            data = [file readDataUpToLength:self.limit + 1 error:nil];
            [file closeAndReturnError:nil];
        }
        UTType *type = [UTType typeWithFilenameExtension:url.pathExtension];
        int kind = [type conformsToType:UTTypeImage] ? 2 : 1;
        dispatch_async(dispatch_get_main_queue(), ^{ [self finish:data kind:kind]; });
    });
}
@end

void e_pick_file(void *context, size_t limit, ImportResult result) {
    UIViewController *root = nil;
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if (scene.activationState == UISceneActivationStateForegroundActive && [scene isKindOfClass:UIWindowScene.class]) {
            root = ((UIWindowScene *)scene).keyWindow.rootViewController;
            if (root) break;
        }
    }
    if (active || !root || root.presentedViewController) {
        result(context, NULL, 0, 1);
        return;
    }
    active = [EImport new];
    active.context = context;
    active.limit = limit;
    active.result = result;
    UIDocumentPickerViewController *picker = [[UIDocumentPickerViewController alloc] initForOpeningContentTypes:@[UTTypeData] asCopy:YES];
    picker.delegate = active;
    [root presentViewController:picker animated:YES completion:nil];
    picker.presentationController.delegate = active;
}
